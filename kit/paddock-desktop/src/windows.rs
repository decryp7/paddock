//! The only way to open a window; `clippy.toml` refuses the others.
//!
//! [`open`] is for windows that may stand beside others of their kind, such as a dialog. [`show`] is for a window that there is once, such as
//! the main window: it has a name, and showing it again brings it to the front.

use crate::updates::Last;
use futures::FutureExt;
use futures::future::Shared;
use gpui::text::t;
use gpui::{AnyWindowHandle, App, Entity, Global, Render, SharedString, Task, Window, WindowId, WindowOptions};
use std::any::TypeId;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;

/// A window that was opened.
pub struct Opened<V> {
    /// Its handle.
    pub window: AnyWindowHandle,
    /// What it shows.
    pub view: Entity<V>,
}

/// Why there is no window as it was asked for.
#[derive(Debug, Clone)]
pub enum OpenError {
    /// It was closed while it opened.
    Closed,
    /// The window with this name shows a view of another type.
    OtherView(SharedString),
    /// GPUI or the system could not open it.
    Failed(Arc<anyhow::Error>),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => f.write_str(&t("window-closed")),
            Self::OtherView(name) => write!(f, "{}: {name}", t("window-other-view")),
            Self::Failed(_) => f.write_str(&t("window-not-opened")),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Failed(e) => Some(&***e),
            Self::Closed | Self::OtherView(_) => None,
        }
    }
}

/// The end of [`show`]: the window, once it is open. It may be dropped; the window opens all the same.
pub type Showing = Shared<Task<Result<AnyWindowHandle, OpenError>>>;

struct Named {
    /// Tells this window from a later one of the same name.
    serial: u64,
    /// The type of its view.
    view: TypeId,
    showing: Showing,
    /// `None` until it is open.
    window: Option<AnyWindowHandle>,
}

#[derive(Default)]
struct Windows {
    next: u64,
    named: HashMap<SharedString, Named>,
    /// What decides whether a window may close.
    asks: HashMap<WindowId, MayClose>,
    /// Holds something while the program is ending.
    ending: Weak<()>,
}

type MayClose = Rc<dyn Fn(&mut Window, &mut App) -> Option<Task<bool>>>;

impl Global for Windows {}

/// Opens a window. When the task is dropped before `build` runs, no window opens; after that the window stays.
#[expect(clippy::disallowed_methods, reason = "this is the one place that opens windows")]
pub fn open<V: Render>(
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<Result<Opened<V>, OpenError>> {
    let opening = gpui::open_window(options, cx, move |window, cx| {
        without_animation(window);
        let view = build(window, cx);
        crate::settings::follow_system(&view, window, cx);
        gpui::focus::watch(&view, window, cx);
        view
    });
    cx.spawn(async move |_| match opening.await {
        Ok((window, view)) => Ok(Opened { window, view }),
        Err(e) => Err(OpenError::Failed(Arc::new(e))),
    })
}

/// Shows the window with this name: brings it to the front, or opens it when it isn't there, also when it went without the program closing it.
/// `options` and `build` count only when it opens. A window of this name with a view of another type stays as it is, and the answer is
/// [`OpenError::OtherView`]. With `focus: false` in the options the window neither takes the focus nor comes to the front.
pub fn show<V: Render>(
    name: impl Into<SharedString>,
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Showing {
    let name = name.into();
    forget_gone(cx);
    if let Some(known) = cx.default_global::<Windows>().named.get(&name) {
        if known.view != TypeId::of::<V>() {
            log::error!("{}", OpenError::OtherView(name.clone()));
            return Task::ready(Err(OpenError::OtherView(name))).shared();
        }
        let (showing, window) = (known.showing.clone(), known.window);
        if let Some(window) = window
            && options.focus
        {
            bring(window, cx);
        }
        return showing;
    }
    let windows = cx.default_global::<Windows>();
    windows.next += 1;
    let serial = windows.next;
    let opening = open(options, cx, build);
    let key = name.clone();
    let task = cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| opened(&key, serial, result.map(|o| o.window), cx))
    });
    let showing = task.shared();
    // One of its own, whoever drops the others: `close` drops the one in `Named`, and then nobody would close the window that still opens.
    let kept = showing.clone();
    cx.spawn(async move |_| {
        // A failure is in the log already (`opened`), and whoever asked for the window has it too.
        let _ = kept.await;
    })
    .detach();
    let named = Named {
        serial,
        view: TypeId::of::<V>(),
        showing: showing.clone(),
        window: None,
    };
    cx.default_global::<Windows>().named.insert(name, named);
    showing
}

/// The open window with this name.
pub fn get(name: &str, cx: &App) -> Option<AnyWindowHandle> {
    let window = cx.try_global::<Windows>()?.named.get(name)?.window?;
    cx.windows().contains(&window).then_some(window)
}

/// Brings the open window with this name to the front. False when there is none.
pub fn to_front(name: &str, cx: &mut App) -> bool {
    let window = get(name, cx);
    if let Some(window) = window {
        bring(window, cx);
    }
    window.is_some()
}

/// Closes the window with this name, also one that is still opening. Nothing happens when there is none.
pub fn close(name: &str, cx: &mut App) {
    if let Some(Named { window: Some(window), .. }) = cx.default_global::<Windows>().named.remove(name) {
        close_window(window, cx);
    }
}

/// Lets the window finish before it closes: with its button, through [`ask_to_close`], or when the program ends ([`end`]). `None` closes it
/// at once. A task first stores what is open or asks the person; with `false` the window stays, and so does the program. When the system ends
/// the program, nobody waits for the task: whatever must not be lost is stored before `may` returns, or on its way.
pub fn before_close(window: &Window, cx: &mut App, may: impl Fn(&mut Window, &mut App) -> Option<Task<bool>> + 'static) {
    let may: MayClose = Rc::new(may);
    window.on_window_should_close(cx, {
        let may = may.clone();
        move |window, cx| closes_now(&may, window, cx)
    });
    cx.default_global::<Windows>().asks.insert(window.window_handle().window_id(), may);
}

/// Whether the window closes at once. If not, it does so by itself as soon as it may.
fn closes_now(may: &MayClose, window: &mut Window, cx: &mut App) -> bool {
    let Some(asked) = may(window, cx) else { return true };
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        if asked.await {
            cx.update(|cx| close_window(handle, cx));
        }
    })
    .detach();
    false
}

/// Closes a window as its button does: it may refuse ([`before_close`]).
pub fn ask_to_close(window: AnyWindowHandle, cx: &mut App) {
    let may = cx.default_global::<Windows>().asks.get(&window.window_id()).cloned();
    cx.defer(move |cx| {
        // The only failure is that the window is closed already.
        let _ = window.update(cx, |_, w, cx| {
            if may.is_none_or(|may| closes_now(&may, w, cx)) {
                w.remove_window();
            }
        });
    });
}

fn asks(cx: &mut App) -> Vec<(AnyWindowHandle, MayClose)> {
    forget_gone(cx);
    let windows = cx.windows();
    let asks = &cx.default_global::<Windows>().asks;
    let ask = |w: AnyWindowHandle| Some((w, asks.get(&w.window_id())?.clone()));
    windows.into_iter().filter_map(ask).collect()
}

fn ask_one(window: AnyWindowHandle, may: &MayClose, cx: &mut App) -> Option<Task<bool>> {
    // A window that closed since has nothing left to say.
    window.update(cx, |_, w, cx| may(w, cx)).ok().flatten()
}

/// The program ends, whatever a window says: each does at once what it does before it closes, and nobody waits for an answer.
pub(crate) fn finish_now(cx: &mut App) {
    for (window, may) in asks(cx) {
        drop(ask_one(window, &may, cx));
    }
}

/// Ends the program with `then`, once every window may close ([`before_close`]) every file that is being saved ([`crate::save`]) is
/// there, and every change of a setting and of the layout is stored. An update that waits for the end is installed then. When one window
/// stays, or the person doesn't want to lose what can't be stored, nothing happens. While one end is under way, another joins it: it does
/// nothing of its own.
pub fn end(cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    end_after(false, cx, then);
}

/// Ends the program as [`quit`] does, installs the update that was fetched, and starts the new version.
pub(crate) fn quit_and_update(cx: &mut App) {
    end_after(true, cx, |cx| cx.quit());
}

fn end_after(update: bool, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    let ending = &mut cx.default_global::<Windows>().ending;
    if ending.upgrade().is_some() {
        return log::info!("the program is ending already");
    }
    let under_way = Rc::new(());
    *ending = Rc::downgrade(&under_way);
    let asks = asks(cx);
    cx.spawn(async move |cx| {
        for (window, may) in asks {
            let asked = cx.update(|cx| ask_one(window, &may, cx));
            if let Some(asked) = asked
                && !asked.await
            {
                return;
            }
        }
        cx.update(|cx| crate::settings::settled(cx)).await;
        // A file that is saved notes its folder in the layout, so the layout is last. A new file may have begun by then.
        loop {
            if !crate::save::may_end(cx).await || !crate::layout::may_end(cx).await {
                return;
            }
            if !cx.update(crate::save::is_running) {
                break;
            }
        }
        let last = crate::updates::install(update, cx).await;
        drop(under_way);
        cx.update(|cx| match last {
            Last::Ends => then(cx),
            Last::StartsAgain => cx.restart(),
            Last::Stays => {}
        });
    })
    .detach();
}

/// Ends the program as [`end`] does. Use it in the place of GPUI's `App::quit`, which asks no window. No lint can say so: GPUI's own macro for
/// tests calls that one.
pub fn quit(cx: &mut App) {
    end(cx, |cx| cx.quit());
}

/// Closes a window, without asking it. It may be called from the window itself: it closes after the present step.
pub fn close_window(window: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<Windows>().named.retain(|_, n| n.window != Some(window));
    cx.defer(move |cx| {
        // The only failure is that the window is closed already.
        let _ = window.update(cx, |_, w, _| w.remove_window());
    });
}

/// Notes how the opening of a named window ended.
fn opened(name: &str, serial: u64, result: Result<AnyWindowHandle, OpenError>, cx: &mut App) -> Result<AnyWindowHandle, OpenError> {
    let named = &mut cx.default_global::<Windows>().named;
    let mine = named.get_mut(name).filter(|n| n.serial == serial);
    match (&result, mine) {
        (Ok(window), Some(mine)) => mine.window = Some(*window),
        (Ok(window), None) => {
            close_window(*window, cx);
            return Err(OpenError::Closed);
        }
        (Err(e), mine) => {
            log::error!("{name}: {:#}", anyhow::Error::from(e.clone()));
            if mine.is_some() {
                named.remove(name);
            }
        }
    }
    result
}

/// Forgets the windows that are closed. A window can go without us: the person closes it, or the system ends it.
fn forget_gone(cx: &mut App) {
    let open = cx.windows();
    let gone = |n: &Named| n.window.is_some_and(|w| !open.contains(&w));
    let windows = cx.default_global::<Windows>();
    windows.named.retain(|_, n| !gone(n));
    windows.asks.retain(|id, _| open.iter().any(|w| w.window_id() == *id));
}

fn bring(window: AnyWindowHandle, cx: &mut App) {
    cx.activate(true);
    cx.defer(move |cx| {
        // The only failure is that the window closed since.
        let _ = window.update(cx, |_, w, _| w.activate_window());
    });
}

/// Opens and closes without the system's animation.
///
/// AppKit runs that animation on a thread of the pool that GPUI's timers use. While the screen is off or locked it doesn't end, so each window
/// opened and closed keeps one thread. After about 64 no timer runs any more, and the program stands still (measured in the GPUI trial).
#[cfg(target_os = "macos")]
fn without_animation(window: &Window) {
    if let Some(window) = ns_window(window) {
        window.setAnimationBehavior(objc2_app_kit::NSWindowAnimationBehavior::None);
    }
}

#[cfg(not(target_os = "macos"))]
fn without_animation(_: &Window) {}

/// The system's window behind GPUI's. A window in memory has none.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "the handle is this live window's NSView, and GPUI's windows live on the main thread"
)]
pub(crate) fn ns_window(window: &Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let view: &objc2_app_kit::NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
}
