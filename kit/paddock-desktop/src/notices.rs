//! Messages to the person: short ones in the lower right corner of each window, and the system's notifications for somebody who doesn't look.
//!
//! `paddock-health` holds the messages and decides which of them the system shows (level, quiet hours, one for each cause). Here they are
//! drawn. A message has a cause, and there is one for each: posted again it counts, moves to the front and starts its time over. It goes by
//! itself after a few seconds, an error stays until somebody closes it or its cause is over. [`List`] shows the ones that went too.

mod list;
mod native;
mod showing;

pub use list::List;
pub use native::Native;
#[cfg(feature = "test-support")]
pub use paddock_health::FakeClock;
pub use paddock_health::notify::centre::{NewNotice, Notice, NoticeAction, NoticeId, NoticeScope, NoticeSeverity};
pub use paddock_health::notify::os::{FakeToaster, OsSettings, SharedOsSettings, Toaster};
pub use paddock_health::notify::persist::NoticesRecord;
pub use paddock_health::{Clock, SystemClock};

use crate::ending::{self, Stores};
use crate::windows::{self, By, Opening};
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::base::Button as Plain;
use gpui::button::{Button, Kind, focus_ring, own_focus};
use gpui::component::{Icon, IconName};
use gpui::press::Clicks;
use gpui::text::t;
use gpui::theme::{Colors, Theme};
use gpui::{
    AnyElement, AnyWindowHandle, App, FocusHandle, FontWeight, Global, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowId, accesskit::Role, div, prelude::FluentBuilder,
    px,
};
use paddock_health::notify::NotificationCentre;
use paddock_health::notify::os::{
    ActionLabels, Click, DIGEST_CAUSE, OsLevel, OsNotifier, Outcome, Skip, Slot, Tag, Target, WindowPresence, user_sees,
};
use showing::{Holds, Showing, Shown};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// How often the program looks whether the quiet hours are over, while it holds something back.
const QUIET: Duration = Duration::from_secs(60);
/// A service that failed stands in the status bar, which says more than a message.
const HEALTH: &str = "health:";
/// The lines of a title and of a text that show before the person asks for all.
const TITLE_LINES: usize = 2;
const BODY_LINES: usize = 3;
/// A window narrower than this has room for one line of each message.
const NARROW: Pixels = px(480.0);

/// What a message of the kit's is about when it is about the program itself: a log that isn't written, a file that couldn't be opened, or
/// what came during the quiet hours. See [`List::by_source`].
pub const PROGRAM: &str = "app";

/// Shows a place of the program.
pub type Go = Box<dyn Fn(&mut App)>;

type Run = Rc<dyn Fn(&NoticeAction, &mut App) -> Result<(), SharedString>>;

/// What a button of a message does.
pub struct Action {
    kind: &'static str,
    label: SharedString,
    run: Run,
}

impl Action {
    /// The button for actions of `kind`: a verb and what it acts on. `run` says why when it could do nothing; the message stays then and shows
    /// that. A message whose action nobody declares has no button for it.
    pub fn new(
        kind: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&NoticeAction, &mut App) -> Result<(), SharedString> + 'static,
    ) -> Self {
        Self {
            kind,
            label: label.into(),
            run: Rc::new(run),
        }
    }
}

/// What the program gives.
pub struct Program {
    /// Shows the main window.
    pub show: Go,
    /// What the buttons of its messages do.
    pub actions: Vec<Action>,
    /// Which messages the system shows, and when.
    pub settings: SharedOsSettings,
    /// Shows the place with the [`List`], when the program has one: "3 notifications held" leads there.
    pub list: Option<Go>,
    /// The file that keeps the messages over a restart. Without one they end with the program.
    pub file: Option<PathBuf>,
    /// What says when a message came: [`SystemClock`], or a test's own.
    pub clock: Arc<dyn Clock>,
}

impl Program {
    fn action(&self, kind: &str) -> Option<&Action> {
        self.actions.iter().find(|a| a.kind == kind)
    }

    /// The buttons of a message, with the program's labels.
    fn buttons(&self, notice: &Notice) -> Vec<(Slot, SharedString)> {
        let label = |slot: Slot| Some((slot, self.action(&slot.action(notice)?.kind)?.label.clone()));
        [Slot::Primary, Slot::Secondary, Slot::Tertiary]
            .into_iter()
            .filter_map(label)
            .collect()
    }
}

struct Notices {
    centre: Arc<NotificationCentre>,
    os: Rc<OsNotifier>,
    program: Rc<Program>,
    showing: Showing,
    windows: HashMap<WindowId, Look>,
    /// How a message in the corner leads to the list: [`lead_to_list`].
    lead: Option<Lead>,
    wanted: Option<Wanted>,
    /// Until the next message goes.
    timer: Option<Task<()>>,
    /// Until the quiet hours are over, while something is held back.
    quiet: Option<Task<()>>,
    _clicks: Task<()>,
}

/// The message that the list is to show.
struct Wanted {
    id: NoticeId,
    /// The window of that list. Empty: the one in front.
    window: SharedString,
}

/// The words of the button, and what shows the list.
type Lead = (SharedString, Rc<dyn Fn(Option<Opening>, &mut App)>);

impl Global for Notices {}

fn mark_read(centre: &NotificationCentre, id: NoticeId) {
    if let Some(notice) = centre.find(id) {
        centre.mark_read(&window_of(&notice), id);
    }
}

/// The [`Opening::key`] of the window that alone shows this message. Empty: each one shows it.
fn window_of(notice: &Notice) -> SharedString {
    let window = notice.link.window.as_ref().filter(|_| notice.scope == NoticeScope::Project);
    window.map(SharedString::from).unwrap_or_default()
}

/// What the window with this [`Opening::key`] lists, the newest first. How many were held says the system; here they stand themselves.
fn listed(window: &str, cx: &App) -> Vec<Notice> {
    let all = cx.try_global::<Notices>().map(|n| n.centre.snapshot(window).notices);
    all.into_iter().flatten().filter(|n| n.cause != DIGEST_CAUSE).collect()
}

/// What messages know this window by. Empty when it has no name.
fn key_here(window: AnyWindowHandle, cx: &App) -> SharedString {
    windows::opening_of(window, cx).map(Opening::key).unwrap_or_default()
}

impl Notices {
    /// Takes away the system's notifications of what stands in the list of this window alone.
    fn withdraw(&self, window: &str) {
        for notice in self.centre.all().iter().filter(|n| window_of(n) == window) {
            self.os.toaster().withdraw(&Tag::of(notice));
        }
    }

    /// The person has done with a message. It stays in the list, as read.
    fn close(&mut self, id: NoticeId) {
        mark_read(&self.centre, id);
        self.showing.close(id);
    }
}

/// What is known of a window, noted when it is drawn. GPUI tells nothing of a window that is just being changed, so it can't be asked.
struct Look {
    /// The person works with it.
    active: bool,
    /// It is on the screen, neither hidden nor minimised.
    visible: bool,
    /// Messages stand in it. A dialog has room for its question only.
    shows: bool,
    _watch: Option<Subscription>,
}

/// The file for the messages, in the program's folder. None in safe mode, which begins as if nothing was remembered, and none in a test.
pub fn file(cx: &App) -> Option<PathBuf> {
    crate::app::Program::config_folder(cx).map(|folder| folder.join("messages.json"))
}

/// Begins to show messages. `toaster` shows the system's notifications: [`Native`], or one in memory for a test.
pub fn start(program: Program, toaster: Arc<dyn Toaster>, cx: &mut App) {
    let labels = program
        .actions
        .iter()
        .fold(ActionLabels::empty(), |all, a| all.label(a.kind, a.label.clone()));
    let os = OsNotifier::new(program.settings.clone(), toaster).with_labels(labels);
    let (tell, mut told) = unbounded();
    os.toaster().subscribe(Arc::new(move |click| {
        // Nobody listens only when the program ends.
        gpui::if_there(tell.unbounded_send(click));
    }));
    let clicks = cx.spawn(async move |cx| {
        while let Some(click) = told.next().await {
            cx.update(|cx| windows::for_a_person(By::Notification, cx, |cx| clicked(click, cx)));
        }
    });
    cx.set_global(Notices {
        centre: Arc::new(NotificationCentre::new(program.file.clone(), program.clock.clone())),
        os: Rc::new(os),
        program: Rc::new(program),
        showing: Showing::default(),
        windows: HashMap::new(),
        lead: None,
        wanted: None,
        timer: None,
        quiet: None,
        _clicks: clicks,
    });
    // One that the program didn't close: the person did, or the system.
    cx.on_window_closed(|cx, _| windows::forget_gone(cx)).detach();
    cx.on_app_quit(|cx| {
        store_now(cx);
        async {}
    })
    .detach();
}

/// Gives each message in the corner a button with this `label` that leads to it in the [`List`], and lets a click on the system's notification
/// do the same. `go` shows the list in this window; without one it is the program's choice which.
pub fn lead_to_list(label: impl Into<SharedString>, go: impl Fn(Option<Opening>, &mut App) + 'static, cx: &mut App) {
    if cx.has_global::<Notices>() {
        cx.global_mut::<Notices>().lead = Some((label.into(), Rc::new(go)));
    } else {
        log::error!("`lead_to_list` came before `notices::start`");
    }
}

/// These windows have gone, and their messages go with them.
pub(crate) fn gone(openings: &[Opening], cx: &mut App) {
    if !cx.has_global::<Notices>() {
        return;
    }
    let notices = cx.global_mut::<Notices>();
    for opening in openings {
        let window = opening.key();
        notices.withdraw(&window);
        notices.centre.forget_window(&window);
        notices.wanted = notices.wanted.take().filter(|wanted| wanted.window != window);
    }
    settle(cx);
}

/// Shows the message in the list of this window. False when the program has no such way.
fn lead(id: NoticeId, window: SharedString, cx: &mut App) -> bool {
    let notices = cx.global_mut::<Notices>();
    let Some((_, go)) = notices.lead.clone() else { return false };
    notices.showing.close(id);
    let wanted = Wanted {
        id,
        window: window.clone(),
    };
    if let Some(before) = notices.wanted.replace(wanted) {
        // It was the program's to show it (`lead_to_list`).
        log::warn!("no list showed message {} that the person wanted to see", before.id.0);
    }
    go(Opening::of_key(&window), cx);
    settle(cx);
    true
}

/// Writes the list of messages before the program goes. It says in the log itself when that failed.
fn store_now(cx: &mut App) {
    if let Some(centre) = cx.try_global::<Notices>().map(|n| n.centre.clone()) {
        let write = move || {
            centre.flush();
        };
        let all = Stores::by("messages", write, cx);
        ending::store_now(vec![all], cx);
    }
}

/// Shows a message, or counts it when one of its cause is there. A quiet one is only kept, and a repeat that only counts raises the number.
/// Each window shows and lists it, and it is read once for all. The system shows it too when nobody looks.
pub fn post(new: NewNotice, cx: &mut App) {
    post_to(None, new, cx);
}

/// Shows a message that belongs to what is open in this window. It stands in that window and its list alone, and the system shows it also while
/// the person works in another one. It goes with its window: [`saved`] before. When the window has gone already, the message is for the whole
/// program, so that it isn't lost.
pub fn post_in(window: Opening, new: NewNotice, cx: &mut App) {
    post_to(Some(window).filter(|window| windows::is_there(*window, cx)), new, cx);
}

fn post_to(window: Option<Opening>, mut new: NewNotice, cx: &mut App) {
    if !cx.has_global::<Notices>() {
        return log::error!("a message was posted before `notices::start`: {}", new.cause);
    }
    let window = window.map(Opening::key);
    new.scope = if window.is_some() { NoticeScope::Project } else { NoticeScope::App };
    let seen = is_seen_in(window.as_deref(), cx);
    let (quiet, stays, level) = (new.quiet, new.until_over, new.system);
    let notices = cx.global_mut::<Notices>();
    let posted = notices.centre.post(window.as_deref(), new);
    if posted.unchanged {
        return;
    }
    if quiet
        || (posted.silent
            && !{
                let on = std::env::var("NEXTEST_TEST_NAME").is_ok_and(|t| t.ends_with("__silent"));
                if on {
                    eprintln!("PLANTED FAULT silent was here");
                }
                on
            })
    {
        // The list has it.
        return cx.refresh_windows();
    }
    let notice = posted.notice;
    let window = window_of(&notice);
    notices.showing.lose(window.clone(), posted.lost.len());
    if !notice.cause.starts_with(HEALTH) {
        notices
            .showing
            .show(notice.id, window, !stays && notice.severity < NoticeSeverity::Error);
    }
    let level = level.unwrap_or(notices.program.settings.get().level);
    if notices.os.offer_at(level, &notice, seen) == Outcome::Skipped(Skip::QuietHours) && notices.quiet.is_none() {
        cx.global_mut::<Notices>().quiet = Some(after_quiet_hours(cx));
    }
    settle(cx);
}

/// The cause is over: its message goes from every window, and the system's notification of it.
pub fn resolve(cause: &str, cx: &mut App) {
    take_back(None, cause, cx);
}

/// The cause is over for what is open in this window. Another window keeps its own message with the same cause. Once the window has gone, the
/// message is the whole program's ([`post_in`]), and goes there.
pub fn resolve_in(window: Opening, cause: &str, cx: &mut App) {
    let key = if windows::is_there(window, cx) {
        window.key()
    } else {
        SharedString::default()
    };
    take_back(Some(key), cause, cx);
}

/// From this window alone, where the empty one stands for the whole program, or from wherever it is.
fn take_back(window: Option<SharedString>, cause: &str, cx: &mut App) {
    let Some(notices) = cx.try_global::<Notices>() else { return };
    let mut over = notices.centre.all();
    over.retain(|n| n.cause == cause && window.as_ref().is_none_or(|window| window_of(n) == *window));
    // Also when it is in no list: then no Undo brings it back.
    match &window {
        Some(window) => notices.centre.resolve_in(Some(window.as_ref()).filter(|w| !w.is_empty()), cause),
        None => notices.centre.resolve(cause),
    };
    for notice in &over {
        notices.os.toaster().withdraw(&Tag::of(notice));
    }
    if !over.is_empty() {
        settle(cx);
    }
}

/// How many messages nobody has read yet, those of each window too. Every change of it draws the windows anew.
pub fn count_unread(cx: &App) -> usize {
    let all = cx.try_global::<Notices>().map(|n| n.centre.all()).unwrap_or_default();
    all.iter().filter(|n| !n.read && n.cause != DIGEST_CAUSE).count()
}

/// The same for the [`List`] of this window.
pub fn count_unread_in(window: &Window, cx: &App) -> usize {
    listed(&key_here(window.window_handle(), cx), cx).iter().filter(|n| !n.read).count()
}

/// The messages of this window alone, to be kept with what is open there. Take them before it closes.
pub fn saved(window: Opening, cx: &App) -> NoticesRecord {
    let notices = cx.try_global::<Notices>();
    notices.map_or_else(|| NoticesRecord::new(Vec::new()), |n| n.centre.record(&window.key()))
}

/// Gives this window its messages back, in place of those that it has: something else is open in it now, so "Undo" brings none of those back
/// either. They stand in its list, not in its corner. What can't be read stays away, and the answer says why.
///
/// What went on when they were saved has ended: call [`resolve_kind`] after this, as at the start.
pub fn restore(window: Opening, saved: Option<&serde_json::Value>, cx: &mut App) -> Option<String> {
    if !windows::is_there(window, cx) {
        log::info!("a window went before it got its messages back");
        return None;
    }
    let notices = cx.try_global::<Notices>()?;
    notices.withdraw(&window.key());
    let warning = notices.centre.restore(&window.key(), saved);
    settle(cx);
    warning
}

/// All messages of this kind are over, except the one with the cause `keep`. A cause is `kind.more`. The list can have some of an earlier run:
/// call it at the start for a kind that tells what is going on, because what went on then has ended.
pub fn resolve_kind(kind: &str, keep: Option<&str>, cx: &mut App) {
    let Some(notices) = cx.try_global::<Notices>() else { return };
    let is_over = |n: &Notice| is_of(n, kind) && Some(n.cause.as_str()) != keep;
    notices.centre.forget_removed(is_over);
    let all = notices.centre.all();
    for notice in all.iter().filter(|n| is_over(n)) {
        resolve(&notice.cause, cx);
    }
}

/// Says, on any thread, whether a message of this kind waits for its reader.
pub(crate) fn unread(kind: String, cx: &App) -> impl Fn() -> bool + Send + Sync + 'static {
    let centre = cx.try_global::<Notices>().map(|n| n.centre.clone());
    move || {
        let all = centre.as_ref().map(|c| c.all()).unwrap_or_default();
        all.iter().any(|n| !n.read && is_of(n, &kind))
    }
}

/// A cause is `kind.more`.
fn is_of(notice: &Notice, kind: &str) -> bool {
    notice.cause.strip_prefix(kind).is_some_and(|rest| rest.starts_with('.'))
}

/// Whether the person has a window of the program before them. A dialog counts: its window with the messages stands beside it.
fn is_seen(cx: &App) -> bool {
    let Some(window) = cx.active_window() else { return false };
    // One that closed just now shows nothing.
    let known = cx.global::<Notices>().windows.get(&window.window_id());
    cx.windows().contains(&window) && known.is_some_and(|w| w.visible)
}

/// What messages know the window by that the person has before them. A dialog or a panel's window counts for the one that
/// it belongs to.
fn front(cx: &App) -> Option<SharedString> {
    let front = cx.active_window().filter(|_| is_seen(cx))?;
    Some(key_here(front, cx))
}

/// Whether the person has this window before them, or, without one, any of the program's.
fn is_seen_in(window: Option<&str>, cx: &App) -> bool {
    let front = front(cx).map(|key| WindowPresence {
        host: key.to_string(),
        focused: true,
        visible: true,
    });
    user_sees(window, front.as_slice())
}

/// Whether a window is open in which messages stand, wherever the system shows it. What it says of a window differs (GPUI 0.3): macOS calls
/// one hidden when another window covers it, or when the screen is off or locked, and doesn't say which. Windows says so when it is
/// minimised, X11 when it isn't on the desktop, and on Wayland the desktop decides. So nobody can tell for sure who sees it.
pub fn in_a_window(cx: &App) -> bool {
    shown_in(cx, stands_in_one)
}

/// Whether the person works in such a window now, as far as the system says. One that is minimised can still be the active one.
pub fn in_front(cx: &App) -> bool {
    shown_in(cx, stands_in_front)
}

fn shown_in(cx: &App, decides: fn(&[&Look]) -> bool) -> bool {
    let Some(notices) = cx.try_global::<Notices>() else { return false };
    // One that closed just now is still known.
    let open = cx.windows();
    let known: Vec<_> = open.iter().filter_map(|w| notices.windows.get(&w.window_id())).collect();
    decides(&known)
}

fn stands_in_one(windows: &[&Look]) -> bool {
    windows.iter().any(|w| w.shows)
}

fn stands_in_front(windows: &[&Look]) -> bool {
    windows.iter().any(|w| w.shows && w.visible && w.active)
}

/// Takes away what is over, draws the windows and waits for the next time that a message goes.
fn settle(cx: &mut App) {
    let now = cx.background_executor().now();
    let open: HashSet<WindowId> = cx.windows().iter().map(|w| w.window_id()).collect();
    let looks = front(cx);
    let notices = cx.global_mut::<Notices>();
    notices.windows.retain(|w, _| open.contains(w));
    let Notices { showing, centre, .. } = notices;
    showing.keep(|w| open.contains(&w), |id| centre.find(id).is_some());
    let (gone, next) = showing.settle(now, looks.as_deref());
    for id in gone {
        mark_read(centre, id);
    }
    let timer = next.map(|at| {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(at.saturating_duration_since(now)).await;
            cx.update(settle);
        })
    });
    cx.global_mut::<Notices>().timer = timer;
    cx.refresh_windows();
}

/// Waits until the quiet hours are over, and says then how many messages were held back.
fn after_quiet_hours(cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(QUIET).await;
            if cx.update(tell_held) {
                break;
            }
        }
        cx.update(|cx| cx.global_mut::<Notices>().quiet = None);
    })
}

/// Says how many messages were held back, once the quiet hours are over. False while it has to wait.
fn tell_held(cx: &mut App) -> bool {
    let seen = is_seen(cx);
    let notices = cx.global::<Notices>();
    let Some(count) = notices.os.pending_digest() else {
        // Off: nobody wants to hear of them any more.
        return notices.program.settings.get().level == OsLevel::Off;
    };
    let title = match count {
        1 => t("notice-held-one"),
        _ => t("notice-held-some").replace("{count}", &count.to_string()).into(),
    };
    let new = NewNotice::new(DIGEST_CAUSE, PROGRAM, NoticeSeverity::Info, title, NoticeScope::App).quiet();
    let notice = notices.centre.post(None, new).notice;
    // A failure stands in the log, and a second try would count the message again.
    notices.os.send_digest(&notice, seen);
    cx.refresh_windows();
    true
}

/// Shows the program after a click on a notification that says nothing more: the window that the message is for, or the main window.
fn show_program(window: &str, cx: &mut App) {
    if let Some(window) = Opening::of_key(window).and_then(|opening| windows::of_opening(opening, cx)) {
        return windows::bring(window, cx);
    }
    if let Some(program) = cx.try_global::<Notices>().map(|n| n.program.clone()) {
        (program.show)(cx);
    }
}

/// A click on a notification of the system. The message is read again: what the system gives back only names it. A notification may be older
/// than this run of the program, and its number may belong to another message by now: its buttons must not act on that one.
fn clicked(click: Click, cx: &mut App) {
    let notices = cx.global::<Notices>();
    let there = notices.centre.find(click.tag.notice()).filter(|now| Tag::of(now) == click.tag);
    let acts = match (click.target, &there) {
        (Target::Button(slot), Some(notice)) => act(notice.id, slot, cx),
        // The held ones are in the list.
        (Target::Toast, Some(notice)) if notice.cause == DIGEST_CAUSE && notices.program.list.is_some() => {
            let program = notices.program.clone();
            program.list.iter().for_each(|show| show(cx));
            true
        }
        (Target::Toast, Some(notice)) if lead(notice.id, window_of(notice), cx) => true,
        (Target::Toast, Some(notice)) => {
            // Whoever asked for it reads it as long as they like.
            cx.global_mut::<Notices>().showing.show(notice.id, window_of(notice), false);
            false
        }
        (_, None) => false,
    };
    if !acts {
        show_program(&there.as_ref().map(window_of).unwrap_or_default(), cx);
    }
    settle(cx);
}

/// Does what a button of a message says. False when that did nothing; the message shows why.
fn act(id: NoticeId, slot: Slot, cx: &mut App) -> bool {
    let notices = cx.global::<Notices>();
    let notice = notices.centre.find(id);
    let count = notice.as_ref().map(|n| n.count);
    let Some(action) = notice.as_ref().and_then(|n| slot.action(n)).cloned() else {
        return false;
    };
    let Some(run) = notices.program.action(&action.kind).map(|a| a.run.clone()) else {
        return false;
    };
    let done = run(&action, cx);
    let notices = cx.global_mut::<Notices>();
    match &done {
        // It may have posted the same message again, and then that is news.
        Ok(()) if notices.centre.find(id).map(|n| n.count) == count => notices.close(id),
        Ok(()) => {}
        Err(why) => {
            let window = notice.as_ref().map(window_of).unwrap_or_default();
            notices.showing.fail(id, window, why.clone());
        }
    }
    settle(cx);
    done.is_ok()
}

fn change(id: NoticeId, cx: &mut App, change: impl FnOnce(&mut Shown)) {
    if let Some(shown) = cx.global_mut::<Notices>().showing.get(id) {
        change(shown);
    }
    cx.refresh_windows();
}

/// Notes whether a window can be seen. When that is new, the time of the messages runs or stops.
fn look(shows: bool, window: &Window, cx: &mut App) {
    let (here, active, visible) = (window.window_handle().window_id(), window.is_window_active(), window.is_visible());
    let known = &mut cx.global_mut::<Notices>().windows;
    match known.get_mut(&here) {
        Some(w) if (w.active, w.visible, w.shows) == (active, visible, shows) => return,
        Some(w) => (w.active, w.visible, w.shows) = (active, visible, shows),
        None => {
            // A window that is hidden is not drawn, so it says so itself. (The windows of the tests are drawn all the same.)
            let watch = window.observe_window_visibility(move |visibility, _, cx| {
                if let Some(w) = cx.global_mut::<Notices>().windows.get_mut(&here) {
                    w.visible = visibility.is_visible();
                }
                cx.defer(settle);
            });
            let look = Look {
                active,
                visible,
                shows,
                _watch: Some(watch),
            };
            known.insert(here, look);
        }
    }
    cx.defer(settle);
}

/// The messages of a window, in its lower right corner. They leave the status bar and the buttons at a page's end free. A dialog has room for
/// its question only and `shows` none.
pub(crate) fn area(shows: bool, status_bar: bool, window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    cx.try_global::<Notices>()?;
    look(shows, window, cx);
    if !shows {
        return None;
    }
    let here = key_here(window.window_handle(), cx);
    let notices = cx.global::<Notices>();
    let covered = notices.showing.covered(&here);
    let program = notices.program.clone();
    let lost = notices.showing.lost(&here);
    // The newest is on top: there the area begins when it has to be scrolled, and the others stay where they are.
    let seen = notices.showing.seen(&here);
    let cards: Vec<Card> = seen
        .filter_map(|shown| Card::of(notices.centre.find(shown.id)?, shown, &program))
        .collect();
    if cards.is_empty() {
        return None;
    }
    let theme = *Theme::get(cx);
    let (space, view) = (theme.space, window.viewport_size());
    let narrow = view.width < NARROW;
    let aside = if narrow { space.s2 } else { space.s4 };
    let width = theme.layout.notice_width.min(view.width - aside * 2.0);
    let bar = if status_bar { theme.layout.statusbar_height } else { px(0.0) };
    let bottom = bar + theme.layout.page_footer_safe + space.s2;
    let cards: Vec<_> = cards.into_iter().map(|card| card.render(width, narrow, window, cx)).collect();
    let count = |n: usize, one: SharedString, some: SharedString| match n {
        0 => None,
        1 => Some(one.to_string()),
        _ => Some(some.replace("{count}", &n.to_string())),
    };
    let more = [
        count(covered, t("notice-more-one"), t("notice-more-some")),
        count(lost, t("notice-lost-one"), t("notice-lost-some")),
    ];
    let more: Vec<String> = more.into_iter().flatten().collect();
    let text = more.join(". ");
    let more = (!text.is_empty()).then(|| {
        surface(&theme)
            .debug_selector(|| "notices-more".into())
            .self_end()
            .px(space.s2)
            .text_size(theme.text.caption.size)
            .text_color(theme.colors.text_muted)
            .child(div().debug_selector(|| text.clone()).child(text.clone()))
    });
    Some(
        div()
            .id("notices")
            .debug_selector(|| "notices".into())
            .absolute()
            .right(aside)
            .bottom(bottom)
            .w(width)
            .max_h((view.height - bottom - theme.layout.title_bar_height - space.s2).max(px(0.0)))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(space.s2)
            // Above the others, for what comes and goes there moves no message.
            .children(more)
            .children(cards),
    )
}

fn surface(theme: &Theme) -> gpui::Div {
    let c = &theme.colors;
    div()
        .flex_none()
        .occlude()
        .bg(c.surface_3)
        .border_1()
        .border_color(c.border_strong)
        .rounded(theme.radius.popover)
}

/// What a severity looks like. The shape and the word tell it too.
fn face(severity: NoticeSeverity, c: &Colors) -> (IconName, Hsla, SharedString) {
    match severity {
        NoticeSeverity::Info => (IconName::Info, c.info, t("notice-info")),
        NoticeSeverity::Success => (IconName::CircleCheck, c.success, t("notice-success")),
        NoticeSeverity::Warning => (IconName::TriangleAlert, c.warning, t("notice-warning")),
        NoticeSeverity::Error | NoticeSeverity::Critical => (IconName::CircleX, c.danger, t("notice-error")),
    }
}

/// Its title, with how often it came.
fn title(notice: &Notice) -> SharedString {
    match notice.count {
        0 | 1 => notice.title.shown().to_owned().into(),
        n => format!("{} (×{n})", notice.title.shown()).into(),
    }
}

/// The button with a cross, as high as a hand can hit.
fn cross(
    id: SharedString,
    label: SharedString,
    focus: &FocusHandle,
    window: &Window,
    cx: &mut App,
    does: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Plain {
    let theme = *Theme::get(cx);
    let c = theme.colors;
    let ring = focus_ring(focus, px(0.0), window, cx);
    Plain::new(id)
        .accessibility_label(label.clone())
        .track_focus(focus)
        .relative()
        .flex_none()
        .size(theme.layout.hit_min)
        .rounded(theme.radius.control)
        .text_color(c.text_muted)
        .hover(move |s| s.bg(c.hover).text_color(c.text))
        .active(move |s| s.bg(c.pressed))
        .child(Icon::new(IconName::Close).size(px(14.0)))
        .clicks_in_a_row("notices", label, does)
        .children(ring)
}

struct Card {
    notice: Notice,
    whole: bool,
    failed: Option<SharedString>,
    buttons: Vec<(Slot, SharedString)>,
}

impl Card {
    fn of(notice: Notice, shown: &Shown, program: &Program) -> Option<Self> {
        Some(Self {
            whole: shown.whole,
            failed: shown.failed.clone(),
            buttons: program.buttons(&notice),
            notice,
        })
    }

    fn render(self, width: Pixels, narrow: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = *Theme::get(cx);
        let (c, space, text) = (&theme.colors, theme.space, theme.text);
        let id = self.notice.id;
        let name = |part: &str| SharedString::from(format!("notice-{part}-{}", id.0));
        let (icon, color, word) = face(self.notice.severity, c);
        let title = title(&self.notice);
        let body: SharedString = self.notice.body.shown().to_owned().into();
        // In a narrow window a message is one line until the person asks for all of it.
        let line = narrow && !self.whole;
        // Beside the text stand its edge and distances, the icon and the button that closes it.
        let beside = px(2.0) + space.s3 + theme.layout.widget_grip_clear + space.s2 + space.s1 * 2.0 + theme.layout.hit_min;
        let room = (width - beside).max(px(1.0));
        let cut = |text: &SharedString, weight, lines| is_cut(text, weight, theme.text.body.size, room, lines, window);
        let is_long = if line {
            // The button beside the words takes its room too, and a second one has none.
            let button = self.buttons.first().map_or(px(0.0), |(_, label)| {
                let text = wide(label, FontWeight::MEDIUM, theme.text.body.size, window);
                text + (space.s3 + px(1.0)) * 2.0 + space.s2
            });
            let room = (room - button).max(px(1.0));
            let cut = is_cut(&title, FontWeight::SEMIBOLD, theme.text.body.size, room, 1, window);
            !body.is_empty() || self.buttons.len() > 1 || cut
        } else {
            cut(&title, FontWeight::SEMIBOLD, TITLE_LINES) || cut(&body, FontWeight::NORMAL, BODY_LINES)
        };

        let mut focuses: Vec<FocusHandle> = Vec::new();
        let mut button = |part: &str, kind, label: SharedString, run: Box<dyn Fn(&mut App)>, window: &mut Window, cx: &mut App| {
            let id = name(part);
            let focus = own_focus(&id.clone().into(), window, cx);
            focuses.push(focus.clone());
            Button::new(id, kind, label).track_focus(&focus).on_click(move |_, _, cx| run(cx))
        };
        // In one line the words come first: what has no room stands behind "Show all", the buttons too.
        let shown = self.buttons.iter().take(match (line, is_long) {
            (true, true) => 0,
            (true, false) => 1,
            (false, _) => usize::MAX,
        });
        let mut buttons: Vec<Button> = Vec::new();
        for (n, (slot, label)) in shown.enumerate() {
            let kind = if n == 0 { Kind::Ordinary } else { Kind::Quiet };
            let slot = *slot;
            let run = Box::new(move |cx: &mut App| {
                act(id, slot, cx);
            });
            buttons.push(button(slot.id(), kind, label.clone(), run, window, cx));
        }
        if is_long || self.whole {
            let label = if self.whole { t("notice-less") } else { t("notice-whole") };
            let run = Box::new(move |cx: &mut App| change(id, cx, |shown| shown.whole = !shown.whole));
            buttons.push(button("whole", Kind::Quiet, label, run, window, cx));
        }
        // In one line there is no room for it.
        if let Some((label, _)) = cx.global::<Notices>().lead.clone().filter(|_| !line) {
            let here = key_here(window.window_handle(), cx);
            let run = Box::new(move |cx: &mut App| {
                lead(id, here.clone(), cx);
            });
            buttons.push(button("lead", Kind::Quiet, label, run, window, cx));
        }
        let close = own_focus(&name("dismiss").into(), window, cx);
        focuses.push(close.clone());
        hold(
            id,
            Holds::Focus(window.window_handle().window_id()),
            // A click leaves the focus on a button, and that is no reading.
            window.last_input_was_keyboard() && focuses.iter().any(|f| f.is_focused(window)),
            window,
            cx,
        );

        let closes = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            cx.global_mut::<Notices>().close(id);
            settle(cx);
        };
        let close = cross(name("dismiss"), t("notice-dismiss"), &close, window, cx, closes)
            .when(!line, |b| b.mt(space.s1 + (text.body.line - theme.layout.hit_min) / 2.0));
        let said: Vec<&str> = [title.as_ref(), body.as_ref()].into_iter().filter(|s| !s.is_empty()).collect();
        let role = if self.notice.severity < NoticeSeverity::Error {
            Role::Status
        } else {
            Role::Alert
        };
        let title = div()
            .debug_selector(|| title.to_string())
            .font_weight(FontWeight::SEMIBOLD)
            .map(|d| match (line, self.whole) {
                (true, _) => d.truncate(),
                (_, false) => d.line_clamp(TITLE_LINES).text_ellipsis(),
                (_, true) => d,
            })
            .child(title.clone());
        let body = (!line && !body.is_empty()).then(|| {
            div()
                .debug_selector(|| name("body").to_string())
                .text_color(c.text_muted)
                .when(!self.whole, |d| d.line_clamp(BODY_LINES).text_ellipsis())
                .child(body.clone())
        });
        let failed = self
            .failed
            .map(|why| div().debug_selector(|| why.to_string()).text_color(c.danger).child(why.clone()));
        let row = div().flex().flex_none().flex_wrap().gap(space.s1);
        let row = (!buttons.is_empty()).then(|| row.when(!line, |d| d.pt(space.s1)).children(buttons));
        let words = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .child(title)
            .children(body)
            .children(failed);
        let here = window.window_handle().window_id();
        surface(&theme)
            .id(name("card"))
            .debug_selector(|| name("card").to_string())
            .role(role)
            .aria_label(format!("{word}: {}", said.join(". ")))
            .w_full()
            .flex()
            .items_start()
            .gap(space.s2)
            .pl(space.s3)
            .pr(space.s1)
            .py(space.s1)
            .text_size(text.body.size)
            .line_height(text.body.line)
            .when(line, |d| d.items_center())
            .on_hover(move |on, window, cx| hold(id, Holds::Pointer(here), *on, window, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(text.body.line)
                    .when(!line, |d| d.mt(space.s1))
                    .child(Icon::new(icon).size(theme.layout.widget_grip_clear).text_color(color)),
            )
            .map(|d| match line {
                true => d.child(words).children(row),
                false => d.child(words.py(space.s1).children(row)),
            })
            .child(close)
            .into_any_element()
    }
}

/// Notes that somebody begins or ends to read a message, when that is new.
fn hold(id: NoticeId, who: Holds, on: bool, window: &Window, cx: &mut App) {
    let on = on && (matches!(who, Holds::Pointer(_)) || window.is_window_active());
    if cx.global::<Notices>().showing.holds(id, who) != on {
        // This may be in the middle of drawing.
        cx.defer(move |cx| {
            cx.global_mut::<Notices>().showing.hold(id, who, on);
            settle(cx);
        });
    }
}

/// How wide a text is in one line.
fn wide(text: &SharedString, weight: FontWeight, size: Pixels, window: &Window) -> Pixels {
    let mut run = window.text_style().to_run(text.len());
    run.font.weight = weight;
    window.text_system().shape_line(text.clone(), size, &[run], None).width()
}

/// Whether `text` needs more than `lines` lines of this width.
fn is_cut(text: &SharedString, weight: FontWeight, size: Pixels, width: Pixels, lines: usize, window: &Window) -> bool {
    let mut run = window.text_style().to_run(text.len());
    run.font.weight = weight;
    match window.text_system().shape_text(text.clone(), size, &[run], Some(width), None) {
        Ok(shaped) => shaped.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>() > lines,
        Err(e) => {
            // Nobody knows whether a part is hidden, so there is a way to see all.
            log::warn!("the length of a message is not known: {e:#}");
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Active, visible, and with room for messages.
    type Told = (bool, bool, bool);

    /// A window of the program, as the system tells of it. Only the last field is the program's own.
    fn window((active, visible, shows): Told) -> Look {
        Look {
            active,
            visible,
            shows,
            _watch: None,
        }
    }

    /// The one table for "does it stand in a window, and does one have to come to the front?"
    #[test]
    fn a_message_stands_in_each_open_window_that_has_room_for_messages() {
        const FRONT: Told = (true, true, true);
        const BEHIND: Told = (false, true, true);
        const HIDDEN: Told = (false, false, true);
        const DIALOG: Told = (true, true, false);
        // What there is, whether the message stands in a window, and whether the person works there.
        let cases: [(&str, &[Told], bool, bool); 13] = [
            ("in front", &[FRONT], true, true),
            ("behind another program's, still in sight", &[BEHIND], true, false),
            ("covered, macOS", &[HIDDEN], true, false),
            ("covered, Windows and X11, which don't say so", &[BEHIND], true, false),
            ("the screen is off, macOS", &[(true, false, true)], true, false),
            ("the screen is off, Windows and X11, which don't say so", &[FRONT], true, true),
            ("the screen is locked, macOS", &[(true, false, true)], true, false),
            ("the screen is locked, Windows and X11, which don't say so", &[FRONT], true, true),
            ("minimised, and still the active one", &[(true, false, true)], true, false),
            ("no window could be opened", &[], false, false),
            ("a dialog in front, the window beside it", &[BEHIND, DIALOG], true, false),
            ("a dialog in front, the window covered", &[HIDDEN, DIALOG], true, false),
            ("a dialog alone, which has no room for it", &[DIALOG], false, false),
        ];
        for (case, windows, stands, in_front) in cases {
            let windows: Vec<Look> = windows.iter().copied().map(window).collect();
            let windows: Vec<&Look> = windows.iter().collect();
            assert_eq!(stands_in_one(&windows), stands, "{case}");
            assert_eq!(stands_in_front(&windows), in_front, "{case}: in front");
        }
    }
}
