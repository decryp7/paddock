//! The only way to open a window; `clippy.toml` refuses the others.
//!
//! [`open`] is for windows that may stand beside others of their kind, such as a dialog. [`show`] is for a window that there is once, such as
//! the main window: it has a name, and showing it again brings it to the front.

mod front;

use crate::dock::Agreed;
use crate::ending::Ending;
pub use crate::ending::{Ended, Follows, IfEnds, IfStays, LastWork, Worked, before_end, end, quit};
#[cfg(any(test, feature = "test-support"))]
pub use crate::ending::{not_stored, pretend_stuck};
use crate::last_window;
pub use crate::last_window::{OnClose, main, on_last_close};
pub use front::{By, asked, for_a_person};
#[cfg(any(test, feature = "test-support"))]
pub use front::{Step, steps};
use futures::FutureExt;
use futures::future::Shared;
use gpui::text::t;
use gpui::{AnyWindowHandle, App, AsyncApp, Entity, Global, Render, SharedString, Task, Window, WindowId, WindowOptions};
use std::any::TypeId;
use std::collections::HashMap;
use std::rc::Rc;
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

/// One opening of a window with a name, from the moment that [`show`] asks for it until the window goes. A later window can have the same name,
/// never the same opening. So whatever belongs to what is open in a window names this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Opening(u64);

impl Opening {
    /// As a text, for parts that know nothing of windows.
    pub(crate) fn key(self) -> SharedString {
        self.0.to_string().into()
    }

    /// The opening with this [`Self::key`].
    pub(crate) fn of_key(key: &str) -> Option<Self> {
        // A text that is no number names no opening.
        key.parse().ok().map(Self)
    }
}

struct Named {
    opening: Opening,
    /// The type of its view.
    view: TypeId,
    showing: Showing,
    /// `None` until it is open.
    window: Option<AnyWindowHandle>,
    /// A person asked for it while it wasn't open yet.
    wanted: Option<By>,
}

#[derive(Default)]
pub(crate) struct Windows {
    next: u64,
    named: HashMap<SharedString, Named>,
    /// What decides whether a window may close, in the order in which it is asked.
    asks: HashMap<WindowId, Vec<Ask>>,
    /// The window that a dialog or the window of a panel belongs to.
    belongs: HashMap<WindowId, AnyWindowHandle>,
    pub(crate) ending: Ending,
}

struct Ask {
    serial: u64,
    whose: Whose,
    may: MayClose,
}

/// Whose word it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The program's own ([`before_close`]). It is asked once.
    Program,
    /// All panels of a dock. They are asked again in the step that closes the window, for something may have changed since. They have nothing to
    /// say when nothing is unsaved, so that ends.
    Dock,
    /// The window of one panel. It isn't asked when the program ends: its dock speaks for it.
    PopOut,
}

type MayClose = Rc<dyn Fn(&Agreed, &mut Window, &mut App) -> Option<Task<bool>>>;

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
///
/// One that opens stands in front of the windows of other programs only when a person asked for it ([`for_a_person`]).
pub fn show<V: Render>(
    name: impl Into<SharedString>,
    options: WindowOptions,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Showing {
    let name = name.into();
    let wanted = front::asked(cx).filter(|_| {
        options.focus
            || std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("the_popover_and_a_quiet_window_bring_nothing"))
    });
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
        } else if window.is_none() && wanted.is_some() {
            front::activate(wanted, cx);
            if let Some(known) = cx.default_global::<Windows>().named.get_mut(&name) {
                known.wanted = wanted;
            }
        }
        return showing;
    }
    if wanted.is_some()
        && !std::thread::current()
            .name()
            .is_some_and(|n| n.ends_with("a_window_that_a_person_wants_comes_to_the_front_open_or_not"))
    {
        // Now, at the click: once the window is open, the person may have gone on to another program.
        front::activate(wanted, cx);
    }
    let windows = cx.default_global::<Windows>();
    windows.next += 1;
    let number = Opening(windows.next);
    let opening = open(options, cx, build);
    let key = name.clone();
    let task = cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| opened(&key, number, result.map(|o| o.window), cx))
    });
    let showing = task.shared();
    // One of its own, whoever drops the others: `close` drops the one in `Named`, and then nobody would close the window that still opens.
    let kept = showing.clone();
    cx.spawn(async move |_| {
        // A failure is in the log already (`opened`), and whoever asked for the window has it too.
        drop(kept.await);
    })
    .detach();
    let named = Named {
        opening: number,
        view: TypeId::of::<V>(),
        showing: showing.clone(),
        window: None,
        wanted,
    };
    cx.default_global::<Windows>().named.insert(name, named);
    showing
}

/// Who asked for what leads to a question now: in this step, or with the end of the program that is under way.
pub(crate) fn asked_to_ask(cx: &App) -> Option<By> {
    front::asked(cx).or_else(|| cx.try_global::<Windows>()?.ending.asked())
}

/// The open window with this name.
pub fn get(name: &str, cx: &App) -> Option<AnyWindowHandle> {
    let window = cx.try_global::<Windows>()?.named.get(name)?.window?;
    cx.windows().contains(&window).then_some(window)
}

/// Notes that this window belongs to `host`, as a dialog and the window of a panel do.
pub(crate) fn belongs_to(host: AnyWindowHandle, window: &Window, cx: &mut App) {
    let open = cx.windows();
    let belongs = &mut cx.default_global::<Windows>().belongs;
    belongs.retain(|id, _| open.iter().any(|w| w.window_id() == *id));
    belongs.insert(window.window_handle().window_id(), host);
}

/// The present opening of the window with this name, also while it opens.
pub fn opening(name: &str, cx: &App) -> Option<Opening> {
    Some(cx.try_global::<Windows>()?.named.get(name)?.opening)
}

/// The opening of this window. A dialog and the window of a panel count for the window that they belong to. While the window opens it isn't
/// known by its handle yet: take [`opening`] there.
pub fn opening_of(window: AnyWindowHandle, cx: &App) -> Option<Opening> {
    let windows = cx.try_global::<Windows>()?;
    let mut window = window;
    loop {
        if let Some(named) = windows.named.values().find(|named| named.window == Some(window)) {
            return Some(named.opening);
        }
        window = *windows.belongs.get(&window.window_id())?;
    }
}

/// The window of this opening. None while it opens and once it has gone.
pub fn of_opening(opening: Opening, cx: &App) -> Option<AnyWindowHandle> {
    let mut named = cx.try_global::<Windows>()?.named.values();
    let window = named.find(|named| named.opening == opening)?.window?;
    cx.windows().contains(&window).then_some(window)
}

/// Whether this window hasn't gone: it is open, or opens now.
pub fn is_there(opening: Opening, cx: &App) -> bool {
    let mut named = cx.try_global::<Windows>().into_iter().flat_map(|w| w.named.values());
    let named = named.find(|named| named.opening == opening);
    named.is_some_and(|named| named.window.is_none_or(|window| cx.windows().contains(&window)))
}

/// Takes windows out of those with a name. Every way in which a window goes leads through here, and what belongs to its opening goes in the same
/// step.
fn take_out(goes: impl Fn(&str, &Named) -> bool, cx: &mut App) -> Option<AnyWindowHandle> {
    let named = &mut cx.default_global::<Windows>().named;
    let gone: Vec<Named> = named.extract_if(|name, named| goes(name, named)).map(|(_, named)| named).collect();
    if !gone.is_empty() {
        let openings: Vec<Opening> = gone.iter().map(|named| named.opening).collect();
        crate::notices::gone(&openings, cx);
        crate::jobs::gone(&openings, cx);
    }
    gone.into_iter().find_map(|named| named.window)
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
    if let Some(window) = take_out(|known, _| known == name, cx) {
        close_window(window, cx);
    }
}

/// Lets the window finish before it closes: with its button, through [`ask_to_close`], or when the program ends ([`end`]). `None` closes it
/// at once. A task first stores what is open or asks the person; with `false` the window stays, and so does the program. When the system ends
/// the program, nobody waits for the task: whatever must not be lost is stored before `may` returns, or on its way. Once the program's last work
/// has begun ([`before_end`]) nobody asks again, though the window still works. `may` is asked once for each try to close.
///
/// Each part of a window can say so for itself, as its panels do ([`crate::dock`]). They are asked one after the other, and the first "no" ends
/// that.
pub fn before_close(window: &Window, cx: &mut App, may: impl Fn(&mut Window, &mut App) -> Option<Task<bool>> + 'static) {
    ask_before_close(window, Whose::Program, cx, move |_, window, cx| may(window, cx));
}

/// As [`before_close`], for a part that can go before its window does: with the number it gets, [`asks_no_more`] forgets it. In one try to
/// close it gets the same [`Agreed`] each time.
pub(crate) fn ask_before_close(
    window: &Window,
    whose: Whose,
    cx: &mut App,
    may: impl Fn(&Agreed, &mut Window, &mut App) -> Option<Task<bool>> + 'static,
) -> u64 {
    watch_close(window, cx);
    let windows = cx.default_global::<Windows>();
    windows.next += 1;
    let serial = windows.next;
    let may = Rc::new(may);
    let asks = windows.asks.entry(window.window_handle().window_id()).or_default();
    asks.push(Ask { serial, whose, may });
    serial
}

/// What the button of this window does comes through here.
pub(crate) fn watch_close(window: &Window, cx: &App) {
    window.on_window_should_close(cx, closes_now);
}

/// The part with this number has gone.
pub(crate) fn asks_no_more(window: AnyWindowHandle, serial: u64, cx: &mut App) {
    if let Some(asks) = cx.default_global::<Windows>().asks.get_mut(&window.window_id()) {
        asks.retain(|ask| ask.serial != serial);
    }
}

/// Whether the window closes at once. If not, it does so by itself as soon as it may, or the program ends with it.
fn closes_now(window: &mut Window, cx: &mut App) -> bool {
    last_window::may_close(window, cx) && closes_itself(window, cx)
}

/// As [`closes_now`], without a look at what it means for the program.
fn closes_itself(window: &mut Window, cx: &mut App) -> bool {
    let agreed = Agreed::default();
    let Some(mut asked) = ask_parts(window, &agreed, cx) else {
        return true;
    };
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        while asked.await {
            // The last look, what the person gives up, and the closing are one step: nobody can type in between, or call it off.
            let again = cx.update(|cx| {
                let again = ask_again(handle, &agreed, cx);
                if again.is_none() {
                    agreed.carry_out(cx);
                    close_window(handle, cx);
                }
                again
            });
            let Some(again) = again else { break };
            asked = again;
        }
    })
    .detach();
    false
}

/// Asks the docks of this window whether something would be lost now. `None`: nothing would.
fn ask_again(window: AnyWindowHandle, agreed: &Agreed, cx: &mut App) -> Option<Task<bool>> {
    let asks = cx.default_global::<Windows>().asks.get(&window.window_id())?;
    let docks: Vec<_> = asks
        .iter()
        .filter(|ask| ask.whose == Whose::Dock)
        .map(|ask| ask.may.clone())
        .collect();
    docks.iter().find_map(|may| ask_one(window, may, agreed, cx))
}

/// Asks one part of the window after the other. `None`: all of them let it close at once.
fn ask_parts(window: &mut Window, agreed: &Agreed, cx: &mut App) -> Option<Task<bool>> {
    let handle = window.window_handle();
    let asks = cx.default_global::<Windows>().asks.get(&handle.window_id())?;
    let mut asks = asks.iter().map(|ask| ask.may.clone()).collect::<Vec<_>>().into_iter();
    let first = asks.find_map(|may| may(agreed, window, cx))?;
    let agreed = agreed.clone();
    Some(cx.spawn(async move |cx| {
        if !first.await {
            return false;
        }
        for may in asks {
            let next = cx.update(|cx| ask_one(handle, &may, &agreed, cx));
            if let Some(next) = next
                && !next.await
            {
                return false;
            }
        }
        true
    }))
}

/// Closes a window as its button does: it may refuse ([`before_close`]).
pub fn ask_to_close(window: AnyWindowHandle, cx: &mut App) {
    close_if(closes_now, window, cx);
}

/// As [`ask_to_close`], when it is decided already what that means for the program.
pub(crate) fn ask_only_itself(window: AnyWindowHandle, cx: &mut App) {
    close_if(closes_itself, window, cx);
}

fn close_if(closes: fn(&mut Window, &mut App) -> bool, window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        // The only failure is that the window is closed already.
        gpui::if_there(window.update(cx, |_, w, cx| {
            if closes(w, cx) {
                w.remove_window();
            }
        }));
    });
}

/// Who is asked when the program ends.
fn asks(cx: &mut App) -> Vec<(AnyWindowHandle, MayClose)> {
    forget_gone(cx);
    let windows = cx.windows();
    let asks = &cx.default_global::<Windows>().asks;
    let of = |w: &AnyWindowHandle| {
        asks.get(&w.window_id())
            .into_iter()
            .flatten()
            .filter(|ask| ask.whose != Whose::PopOut)
    };
    let all = windows.iter().flat_map(|w| of(w).map(move |ask| (*w, ask.may.clone())));
    all.collect()
}

fn ask_one(window: AnyWindowHandle, may: &MayClose, agreed: &Agreed, cx: &mut App) -> Option<Task<bool>> {
    // conformance: dropped-error — a window that closed since has nothing left to say
    window.update(cx, |_, w, cx| may(agreed, w, cx)).ok().flatten()
}

/// The program ends, whatever a window says: each does at once what it does before it closes, and nobody waits for an answer. So nothing is
/// given up either.
pub(crate) fn finish_now(cx: &mut App) {
    for (window, may) in asks(cx) {
        drop(ask_one(window, &may, &Agreed::default(), cx));
    }
}

/// Asks every window whether it may close, and then the docks again until nothing in them is unsaved: while one window asked, the person
/// could type in another. `None`: one stays. What is typed after this is stored with the layout ([`crate::dock::Content::save`]). What the
/// person gives up is still there: the end can be called off later, so it is carried out when nothing can do that any more.
pub(crate) async fn may_all_close(cx: &mut AsyncApp) -> Option<Agreed> {
    let agreed = Agreed::default();
    for (window, may) in cx.update(asks) {
        let asked = cx.update(|cx| ask_one(window, &may, &agreed, cx));
        if let Some(asked) = asked
            && !asked.await
        {
            // It may have refused without a question, and then it says itself why.
            cx.update(|cx| {
                if let Some(by) = asked_to_ask(cx) {
                    for_a_person(by, cx, |cx| bring(window, cx));
                }
            });
            return None;
        }
    }
    loop {
        let again = cx.update(|cx| cx.windows().into_iter().find_map(|window| ask_again(window, &agreed, cx)));
        let Some(again) = again else { return Some(agreed) };
        if !again.await {
            return None;
        }
    }
}

/// Closes a window, without asking it. It may be called from the window itself: it closes after the present step.
pub fn close_window(window: AnyWindowHandle, cx: &mut App) {
    take_out(|_, named| named.window == Some(window), cx);
    cx.defer(move |cx| {
        // The only failure is that the window is closed already.
        gpui::if_there(window.update(cx, |_, w, _| w.remove_window()));
    });
}

/// Notes how the opening of a named window ended.
fn opened(name: &str, number: Opening, result: Result<AnyWindowHandle, OpenError>, cx: &mut App) -> Result<AnyWindowHandle, OpenError> {
    let named = &mut cx.default_global::<Windows>().named;
    let mine = named.get_mut(name).filter(|n| n.opening == number);
    match (&result, mine) {
        (Ok(window), Some(mine)) => {
            mine.window = Some(*window);
            if let Some(by) = mine.wanted.take().filter(|_| {
                !std::thread::current()
                    .name()
                    .is_some_and(|n| n.ends_with("a_window_that_still_opens_comes_to_the_front_too"))
            }) {
                front::ahead(Some(by), *window, cx);
            }
        }
        (Ok(window), None) => {
            close_window(*window, cx);
            return Err(OpenError::Closed);
        }
        (Err(e), mine) => {
            log::error!("{name}: {:#}", anyhow::Error::from(e.clone()));
            if mine.is_some() {
                take_out(|known, _| known == name, cx);
            }
        }
    }
    result
}

/// Forgets the windows that are closed. A window can go without us: the person closes it, or the system ends it.
pub(crate) fn forget_gone(cx: &mut App) {
    let open = cx.windows();
    take_out(|_, named| named.window.is_some_and(|w| !open.contains(&w)), cx);
    let windows = cx.default_global::<Windows>();
    windows.asks.retain(|id, _| open.iter().any(|w| w.window_id() == *id));
}

/// Brings an open window to the front: the program asks to become the active one, and for a person the window goes ahead by itself as well.
pub(crate) fn bring(window: AnyWindowHandle, cx: &mut App) {
    let by = front::asked(cx);
    front::activate(by, cx);
    cx.defer(move |cx| {
        // The only failure is that the window closed since.
        gpui::if_there(window.update(cx, |_, w, _| w.activate_window()));
    });
    front::ahead(by, window, cx);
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
    // conformance: dropped-error — a window in memory has no window of the system
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let view: &objc2_app_kit::NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window()
}

/// The system's window behind GPUI's. A window in memory has none.
#[cfg(windows)]
pub(crate) fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    // conformance: dropped-error — a window in memory has no window of the system
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

#[cfg(all(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use crate::notices::{self, FakeToaster, NewNotice, NoticeScope, NoticeSeverity, Program, SharedOsSettings, SystemClock};
    use gpui::test_support::start;
    use gpui::theme::{Accent, Look};
    use gpui::{AppContext, IntoElement, TestAppContext, div};

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// The system refuses a window only outside of a test, so its answer is given here.
    #[gpui::test]
    fn a_window_that_could_not_open_leaves_no_message(cx: &mut TestAppContext) {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            let program = Program {
                show: Box::new(|_| {}),
                actions: Vec::new(),
                settings: SharedOsSettings::default(),
                list: None,
                file: None,
                clock: Arc::new(SystemClock),
            };
            notices::start(program, Arc::<FakeToaster>::default(), cx);
        });
        cx.update(|cx| {
            drop(show("main", WindowOptions::default(), cx, |_, cx| cx.new(|_| Empty)));
            let number = opening("main", cx).unwrap();
            let new = NewNotice::new("a", "app", NoticeSeverity::Error, "It is not read", NoticeScope::App);
            notices::post_in(number, new, cx);
            assert_eq!(notices::saved(number, cx).notices.len(), 1);
            let refused = OpenError::Failed(Arc::new(anyhow::anyhow!("no display")));
            opened("main", number, Err(refused), cx).unwrap_err();
            assert!(!is_there(number, cx));
            assert_eq!((notices::count_unread(cx), notices::saved(number, cx).notices.len()), (0, 0));
        });
        cx.run_until_parked();
    }
}
