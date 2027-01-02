//! What it means that the last window closes: the program ends, goes on with its icon, or asks. [`decide`] alone says so, before a window
//! closes and after it has gone, with an icon and without one.
//!
//! A program says which of its windows count ([`main`]) and what the person wants ([`on_last_close`]). Without that every window counts, and
//! the program goes on only while its icon can be seen.

use crate::dialogs::{self, Choice};
use crate::{ending, tray, windows};
use gpui::text::{heard, t};
use gpui::theme::Theme;
use gpui::toggle::Checkbox;
use gpui::{AnyWindowHandle, App, AppContext, Context, Global, IntoElement, ParentElement, Render, Styled, Window, WindowId, div};
use paddock_window::close::{CloseChoice, CloseDecision, decide_close};
use std::collections::HashSet;
use std::rc::Rc;

pub use paddock_window::close::OnClose;

type Prefer = Rc<dyn Fn(&App) -> OnClose>;
type Remember = Rc<dyn Fn(OnClose, &mut App)>;

#[derive(Default)]
struct LastWindow {
    /// What the person wants, and where an answer goes that is to be remembered.
    setting: Option<(Prefer, Remember)>,
    mains: HashSet<WindowId>,
    /// The main window in which the question is open.
    asks: Option<WindowId>,
    watches: bool,
}

impl Global for LastWindow {}

/// This is a main window, until it closes: see [`on_last_close`].
pub fn main(window: &Window, cx: &mut App) {
    windows::watch_close(window, cx);
    let id = window.window_handle().window_id();
    cx.default_global::<LastWindow>().mains.insert(id);
}

/// What happens when the last main window ([`main`]) closes, whatever other windows are open. `prefer` reads the person's setting:
/// - [`OnClose::Quit`]: the program ends as with [`windows::quit`]. The window stays until nobody can refuse any more.
/// - [`OnClose::Tray`]: the window closes, and the program goes on with its icon. Its work is the program's to keep.
/// - [`OnClose::Ask`]: the person decides. `remember` hears the answer when it is to be the setting from now on.
///
/// Without an icon that can be seen nothing would lead back, so the program ends. All this is the same on each system.
pub fn on_last_close(prefer: impl Fn(&App) -> OnClose + 'static, remember: impl Fn(OnClose, &mut App) + 'static, cx: &mut App) {
    watch(cx);
    cx.default_global::<LastWindow>().setting = Some((Rc::new(prefer), Rc::new(remember)));
}

/// Listens for windows that have gone. It does nothing the second time.
pub(crate) fn watch(cx: &mut App) {
    if !std::mem::replace(&mut cx.default_global::<LastWindow>().watches, true) {
        cx.on_window_closed(gone).detach();
    }
}

/// What it means that this window closes, or has gone. `None`: nothing for the program.
fn decide(window: WindowId, asked: bool, cx: &App) -> Option<CloseDecision> {
    let last = cx.try_global::<LastWindow>();
    let setting = last.and_then(|last| Some((last.setting.as_ref()?.0.clone(), &last.mains)));
    let (prefer, others) = match setting {
        Some((prefer, mains)) if mains.contains(&window) => (prefer(cx), others(window, cx)),
        // macOS keeps a program without windows, also one without an icon of ours: it stands in the Dock.
        _ if cfg!(target_os = "macos") && !tray::is_there(cx) => return None,
        _ => {
            let popover = tray::popover_window(cx);
            let all = cx.windows().into_iter().filter(|w| Some(*w) != popover && w.window_id() != window);
            (OnClose::Tray, all.count())
        }
    };
    Some(decide_close(prefer, others, tray::is_shown(cx), asked))
}

/// How many main windows are open beside this one.
fn others(window: WindowId, cx: &App) -> usize {
    let mains = cx.try_global::<LastWindow>().map(|last| &last.mains);
    let is_main = |id: &WindowId| mains.is_some_and(|mains| mains.contains(id));
    let open = cx.windows().into_iter().map(|w| w.window_id());
    open.filter(|id| *id != window && is_main(id)).count()
}

fn ends(cx: &mut App) {
    match tray::quit_step(cx) {
        Some(quit) => quit(cx),
        None => ending::quit(cx),
    }
}

/// A window has gone, whoever closed it. Nobody can be asked in it any more: then the program goes on, if its icon is seen.
fn gone(cx: &mut App, window: WindowId) {
    let decision = decide(window, false, cx);
    cx.default_global::<LastWindow>().mains.remove(&window);
    if decision == Some(CloseDecision::Quit) {
        ends(cx);
    }
}

/// Before the window's own questions. False: it doesn't close now; the program ends, or the person is asked.
pub(crate) fn may_close(window: &Window, cx: &mut App) -> bool {
    let (handle, id) = (window.window_handle(), window.window_handle().window_id());
    let last = cx.default_global::<LastWindow>();
    if last.setting.is_none() || !last.mains.contains(&id) {
        return true;
    }
    let asked = last.asks == Some(id);
    if let Some(question) = dialogs::blocking(id, cx).filter(|_| asked) {
        // This closing is the answer. When the program stays after all, no old question stands there.
        windows::close_window(question, cx);
    }
    match decide(id, asked, cx) {
        Some(CloseDecision::Quit) => ends(cx),
        Some(CloseDecision::Ask) => ask(handle, cx),
        Some(CloseDecision::Close | CloseDecision::Background) | None => return true,
    }
    false
}

/// The question, and whether its answer is to be the setting.
struct Question {
    remember: bool,
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let remember = Checkbox::new("remember")
            .label(t("last-window-remember"))
            .checked(self.remember)
            .on_change(cx.listener(|question, on, _, cx| {
                question.remember = *on;
                cx.notify();
            }));
        let space = Theme::get(cx).space.s4;
        let text = heard("message", t("last-window"));
        div().flex().flex_col().gap(space).child(text).child(remember)
    }
}

fn ask(window: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<LastWindow>().asks = Some(window.window_id());
    let choices = vec![
        Choice::new("tray", t("last-window-tray")),
        Choice::new("quit", t("last-window-quit")),
    ];
    let asked = dialogs::ask_with(window, t("last-window-title"), choices, cx, |_, cx| {
        cx.new(|_| Question { remember: true })
    });
    cx.spawn(async move |cx| {
        let answer = asked.await;
        cx.update(|cx| {
            cx.default_global::<LastWindow>().asks = None;
            match answer {
                Ok(Some((choice, question))) => {
                    let choice = if choice == "tray" { CloseChoice::Tray } else { CloseChoice::Quit };
                    answered(window, choice, question.read(cx).remember, cx);
                }
                Ok(None) => {}
                // The dialog that is open there already has come to the front, or the window has gone.
                Err(e) => log::info!("nobody was asked what closing the last window means: {e}"),
            }
        });
    })
    .detach();
}

fn answered(window: AnyWindowHandle, choice: CloseChoice, remember: bool, cx: &mut App) {
    let setting = choice.setting();
    let keep = cx.default_global::<LastWindow>().setting.clone().filter(|_| remember);
    if let Some((_, keep)) = keep {
        keep(setting, cx);
    }
    // Meanwhile another main window can have opened, or the icon gone.
    match decide_close(setting, others(window.window_id(), cx), tray::is_shown(cx), false) {
        CloseDecision::Quit => ends(cx),
        _ => windows::ask_only_itself(window, cx),
    }
}
