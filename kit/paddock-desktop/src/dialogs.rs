//! Dialogs are windows of their own. Each blocks only its parent, stands over it and is as high as its content.
//!
//! Enter answers with the main button, or the one that has the focus. Escape, the cancel button and the window's close button change nothing.
//!
//! GPUI's own `WindowKind::Dialog` is used on Linux only, where nothing else tells the desktop what the window is. GPUI hangs it on whichever
//! window has the focus when it opens. So a question that a window asks while another one has the focus stands above that other one there, and
//! that one waits for the answer too.
//! On macOS and Windows the dialog hangs on its real parent, by `keep_above`.

use crate::frame::{Frame, window_options};
use crate::screens;
use crate::windows::{self, By, OpenError};
use futures::channel::oneshot;
use gpui::base::ElementExt;
use gpui::button::{Button, Kind};
use gpui::component::scroll::ScrollableElement;
use gpui::prelude::FluentBuilder;
use gpui::press::Still;
use gpui::text::{heard, t};
use gpui::theme::Theme;
use gpui::{
    AnyView, AnyWindowHandle, App, AppContext, AsyncApp, Context, Entity, FocusHandle, FontWeight, Global, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, ParentElement, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, WindowId, WindowKind, WindowOptions, div, px, size,
};
use paddock_dialogs::contract::{self, CAP_FRACTION, DIALOG_MIN};
use paddock_dialogs::placement::{Monitor, Rect, TITLE_BAR, place};
use std::collections::HashMap;

use keys::Cancel;
pub use keys::Confirm;

mod keys {
    gpui::actions!(
        paddock_dialog,
        [
            /// Enter was pressed. A view shown by [`own`](super::own) hears it from its text fields, with `on_action`.
            Confirm,
            Cancel
        ]
    );
}

const CONTEXT: &str = "PaddockDialog";
/// The height a dialog opens with. It takes the height of its content as soon as that is drawn.
const FIRST_HEIGHT: f64 = 160.0;

/// A button that answers.
#[derive(Debug, Clone)]
pub struct Choice {
    id: &'static str,
    label: SharedString,
    destroys: bool,
}

impl Choice {
    /// A button; `id` comes back as the answer. Its label is a verb and what it acts on: "Save file", not "Yes".
    pub fn new(id: &'static str, label: impl Into<SharedString>) -> Self {
        Self {
            id,
            label: label.into(),
            destroys: false,
        }
    }

    /// It destroys something. Enter doesn't choose it before the person has moved the focus there.
    pub fn destroys(mut self) -> Self {
        self.destroys = true;
        self
    }
}

/// Something to ask.
pub struct Question {
    /// What is asked, short: "Delete the file?"
    pub title: SharedString,
    /// What happens, in one sentence.
    pub message: SharedString,
    /// The answers. The first is the main one.
    pub choices: Vec<Choice>,
}

/// Why nobody was asked.
#[derive(Debug, Clone)]
pub enum NotAsked {
    /// The parent waits for another dialog, which has come to the front.
    Busy,
    /// The parent is closed.
    NoParent,
    /// The window did not open.
    Window(OpenError),
}

impl std::fmt::Display for NotAsked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str(&t("dialog-busy")),
            Self::NoParent => f.write_str(&t("dialog-no-parent")),
            Self::Window(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for NotAsked {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Window(e) => Some(e),
            Self::Busy | Self::NoParent => None,
        }
    }
}

/// The dialogs, by the window that waits for each; `None` while a dialog opens.
#[derive(Default)]
struct Waiting(HashMap<WindowId, Option<AnyWindowHandle>>);

impl Global for Waiting {}

/// The open dialog that `window` waits for.
pub fn blocking(window: WindowId, cx: &App) -> Option<AnyWindowHandle> {
    let dialog = (*cx.try_global::<Waiting>()?.0.get(&window)?)?;
    // One that the system ended blocks nobody.
    cx.windows().contains(&dialog).then_some(dialog)
}

/// Asks, and gives the `id` of the choice, or `None` when the person cancels. When the task is dropped the question stays, and its answer goes
/// nowhere.
pub fn ask(parent: AnyWindowHandle, question: Question, cx: &mut App) -> Task<Result<Option<&'static str>, NotAsked>> {
    let Question { title, message, choices } = question;
    let asked = open(parent, contract::Kind::Decision, title, cx, move |_, cx| {
        (cx.new(|_| Message(message)), Below::Choices(choices))
    });
    cx.spawn(async move |_| Ok(asked.await?.map(|(id, _)| id)))
}

/// As [`ask`], with a view of its own in the place of the message. Gives the view with the answer, to read what was entered.
pub(crate) fn ask_with<V: Render>(
    parent: AnyWindowHandle,
    title: SharedString,
    choices: Vec<Choice>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<Answer<V>> {
    open(parent, contract::Kind::Decision, title, cx, |window, cx| {
        (build(window, cx), Below::Choices(choices))
    })
}

/// Asks over `window` when it is open, else over the one that the person works with; when that waits for a dialog, over the dialog. `None`: there
/// is no window.
pub(crate) fn ask_on_top(
    window: Option<AnyWindowHandle>,
    question: Question,
    cx: &mut App,
) -> Option<Task<Result<Option<&'static str>, NotAsked>>> {
    let open = cx.windows();
    let window = window.filter(|w| open.contains(w)).or_else(|| cx.active_window());
    let mut window = window.or_else(|| open.first().copied())?;
    while let Some(dialog) = blocking(window.window_id(), cx) {
        window = dialog;
    }
    Some(ask(window, question, cx))
}

/// Shows a form with one button that confirms, and gives its view then, to read what was entered; `None` when the person cancels.
pub fn form<V: Render>(
    parent: AnyWindowHandle,
    title: impl Into<SharedString>,
    confirm: impl Into<SharedString>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<Result<Option<Entity<V>>, NotAsked>> {
    let choices = Below::Choices(vec![Choice::new("confirm", confirm)]);
    let asked = open(parent, contract::Kind::Form, title.into(), cx, |window, cx| {
        (build(window, cx), choices)
    });
    cx.spawn(async move |_| Ok(asked.await?.map(|(_, view)| view)))
}

/// A view with its own buttons, for [`own`]. The two are apart so that the dialog can keep a button under the pointer while the inside changes.
pub trait OwnButtons: Sized + 'static {
    /// What stands above the buttons.
    fn inside(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement;

    /// The row of buttons.
    fn buttons(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement;
}

/// Draws what stands above the buttons of such a view.
struct Inside<V> {
    view: Entity<V>,
    _changes: Subscription,
}

impl<V: OwnButtons> Render for Inside<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.view.update(cx, |view, cx| view.inside(window, cx).into_any_element())
    }
}

/// Draws its buttons.
struct Buttons<V> {
    view: Entity<V>,
    _changes: Subscription,
}

impl<V: OwnButtons> Render for Buttons<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.view.update(cx, |view, cx| view.buttons(window, cx).into_any_element())
    }
}

/// What answers below the body of a dialog.
enum Below {
    /// The dialog's own buttons.
    Choices(Vec<Choice>),
    /// The body's buttons.
    Own(AnyView),
}

/// Shows a view that draws its own buttons: for work that can fail and then says so in the same window, or a button that isn't always on.
/// The view closes with `window.remove_window()`, and Escape closes it too. When it goes, it stops what it began, in its `Drop`. The task ends
/// when the window is closed.
pub fn own<V: OwnButtons>(
    parent: AnyWindowHandle,
    title: impl Into<SharedString>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<Result<(), NotAsked>> {
    let build = |window: &mut Window, cx: &mut App| {
        let view = build(window, cx);
        let buttons = cx.new(|cx| Buttons {
            _changes: cx.observe(&view, |_, _, cx| cx.notify()),
            view: view.clone(),
        });
        let inside = cx.new(|cx| Inside {
            _changes: cx.observe(&view, |_, _, cx| cx.notify()),
            view,
        });
        (inside, Below::Own(buttons.into()))
    };
    let closed = open(parent, contract::Kind::Form, title.into(), cx, build);
    cx.spawn(async move |_| closed.await.map(drop))
}

pub(crate) type Answer<V> = Result<Option<(&'static str, Entity<V>)>, NotAsked>;

fn open<V: Render>(
    parent: AnyWindowHandle,
    kind: contract::Kind,
    title: SharedString,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> (Entity<V>, Below) + 'static,
) -> Task<Answer<V>> {
    let (tell, told) = oneshot::channel();
    let by = windows::asked_to_ask(cx);
    // A task of its own: it frees the parent also when nobody waits for the answer any more. And it starts after the present step, because
    // the parent can't be asked where it is while it handles a click.
    cx.spawn(async move |cx| {
        let answer = show(parent, kind, title, by, cx, build).await;
        // Whoever asked may have stopped waiting.
        if tell.send(answer).is_err() {
            log::debug!("nobody waits for the answer any more");
        }
    })
    .detach();
    // conformance: dropped-error — nobody tells only when the program ends, and then nobody chose anything
    cx.spawn(async move |_| told.await.unwrap_or(Ok(None)))
}

async fn show<V: Render>(
    parent: AnyWindowHandle,
    kind: contract::Kind,
    title: SharedString,
    by: Option<By>,
    cx: &mut AsyncApp,
    build: impl FnOnce(&mut Window, &mut App) -> (Entity<V>, Below) + 'static,
) -> Answer<V> {
    let id = parent.window_id();
    let (options, most) = cx.update(|cx| reserve(parent, kind, by, cx))?;
    let (answer, answered) = oneshot::channel();
    let opening = cx.update(|cx| {
        windows::open(options, cx, move |window, cx| {
            window.set_window_title(&title);
            cx.default_global::<Waiting>().0.insert(id, Some(window.window_handle()));
            windows::belongs_to(parent, window, cx);
            keep_above(parent, window, cx);
            let (body, below) = build(window, cx);
            let shown = body.clone().into();
            let view = cx.new(|cx| Dialog::new(parent, title, below, shown, most, answer, window, cx));
            // The parent draws its shield. When it closed just now, the dialog goes too, and that is seen below.
            gpui::if_there(parent.update(cx, |_, w, _| w.refresh()));
            cx.new(|_| Holder { view, body })
        })
    });
    let opened = match opening.await {
        Ok(opened) => opened,
        Err(e) => {
            cx.update(|cx| free(id, None, cx));
            return Err(NotAsked::Window(e));
        }
    };
    // `opened` goes inside the update: GPUI lets go of a view only at the end of one, and a view that stays gives no answer.
    let body = cx.update(move |cx| {
        // The parent closed before the dialog listened for that.
        if !cx.windows().contains(&parent) {
            windows::close_window(opened.window, cx);
        } else if let Some(by) = by {
            bring(parent, opened.window, by, cx);
        }
        opened.view.read(cx).body.clone()
    });
    // conformance: dropped-error — no answer means that the window went by itself: nobody chose anything
    let choice = answered.await.ok().flatten();
    // Without a choice nobody needs the body. It goes inside an update, for the same reason, so that it stops at once what it began.
    Ok(cx.update(move |_| choice.map(|id| (id, body))))
}

/// Makes the parent wait, and says where its dialog opens and how high it may be.
fn reserve(parent: AnyWindowHandle, kind: contract::Kind, by: Option<By>, cx: &mut App) -> Result<(WindowOptions, Pixels), NotAsked> {
    once(cx);
    let id = parent.window_id();
    let opening = cx.try_global::<Waiting>().is_some_and(|w| w.0.get(&id) == Some(&None));
    if opening || focus_blocking(id, cx) {
        if let Some((by, dialog)) = by.zip(blocking(id, cx)) {
            bring(parent, dialog, by, cx);
        }
        return Err(NotAsked::Busy);
    }
    let asked = parent.update(cx, |_, w, cx| (screens::rect(w.bounds()), screens::of_window(w, cx)));
    // The only failure is that it is closed.
    let (over, screen) = asked.map_err(|_| NotAsked::NoParent)?;
    let monitor = screen.map(|s| s.monitor);
    let min = (DIALOG_MIN.width, FIRST_HEIGHT - TITLE_BAR);
    let at = place(Some(over), monitor, None, (kind.default_width(), min.1), min);
    let (top, most) = room(at.y, monitor);
    let options = WindowOptions {
        // The placement leaves the height of a title bar out.
        window_bounds: Some(screens::window_bounds(Rect {
            x: at.x,
            y: top,
            width: at.width,
            height: at.height + TITLE_BAR,
        })),
        display_id: screen.map(|s| s.id),
        is_resizable: false,
        is_minimizable: false,
        kind: if cfg!(target_os = "linux") {
            WindowKind::Dialog
        } else {
            WindowKind::Normal
        },
        ..window_options()
    };
    cx.default_global::<Waiting>().0.insert(id, None);
    Ok((options, most))
}

/// The one place where a window stops waiting for `dialog`.
fn free(parent: WindowId, dialog: Option<AnyWindowHandle>, cx: &mut App) {
    let waiting = &mut cx.default_global::<Waiting>().0;
    if waiting.get(&parent) == Some(&dialog) {
        waiting.remove(&parent);
    }
}

/// Where a dialog stands that was placed at `top`, and how high it may be: a share of the display. More scrolls. It opens low, and grows
/// down to the height of its content. So it stands high enough for all of its share, wherever its parent is.
fn room(top: f64, monitor: Option<Monitor>) -> (f64, Pixels) {
    let Some(work) = monitor.map(|m| m.work) else {
        return (top, Pixels::MAX);
    };
    let most = work.height * CAP_FRACTION;
    (top.min(work.y + work.height - most), px(most as f32))
}

/// Whether this is a dialog, or a window that waits for one. The person has a question to answer then.
pub(crate) fn asks(window: AnyWindowHandle, cx: &App) -> bool {
    let is_dialog = |w: &Waiting| w.0.values().any(|dialog| *dialog == Some(window));
    blocking(window.window_id(), cx).is_some() || cx.try_global::<Waiting>().is_some_and(is_dialog)
}

/// Brings the dialog that `window` waits for to the front. False when it waits for none.
fn focus_blocking(window: WindowId, cx: &mut App) -> bool {
    let Some(dialog) = blocking(window, cx) else { return false };
    cx.defer(move |cx| {
        // A dialog that closed just now needs no focus.
        gpui::if_there(dialog.update(cx, |_, w, _| w.activate_window()));
    });
    true
}

/// Brings a dialog to the front, over its window, for a person who may work in another program.
fn bring(parent: AnyWindowHandle, dialog: AnyWindowHandle, by: By, cx: &mut App) {
    windows::for_a_person(by, cx, |cx| {
        windows::bring(parent, cx);
        windows::bring(dialog, cx);
    });
}

/// Brings every open dialog to the front, each over its window.
pub(crate) fn to_front(by: By, cx: &mut App) {
    for window in cx.windows() {
        if let Some(dialog) = blocking(window.window_id(), cx) {
            bring(window, dialog, by, cx);
        }
    }
}

/// Lies over a window that waits for a dialog: it takes every click, and the dialog gets the focus back.
pub(crate) fn shield(window: &Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let id = window.window_handle().window_id();
    blocking(id, cx)?;
    // GPUI draws a window again when it gets the focus. So the keys go to the dialog too, not only the clicks.
    if window.is_window_active() {
        focus_blocking(id, cx);
    }
    Some(
        div()
            .debug_selector(|| "shield".into())
            .absolute()
            .inset_0()
            .occlude()
            .bg(Theme::get(cx).colors.scrim)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                focus_blocking(id, cx);
            }),
    )
}

/// The text of a question.
struct Message(SharedString);

impl Render for Message {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        heard("message", self.0.clone())
    }
}

/// The root of the window. It keeps the type of the body for [`form`].
struct Holder<V> {
    view: Entity<Dialog>,
    body: Entity<V>,
}

impl<V: Render> Render for Holder<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

struct Dialog {
    title: SharedString,
    body: AnyView,
    /// The body's own buttons. Without them the dialog draws `choices` and the cancel button.
    own: Option<AnyView>,
    choices: Vec<(Choice, FocusHandle)>,
    /// Of the cancel button; without buttons, of the window.
    cancel: FocusHandle,
    /// How high the window may be.
    most: Pixels,
    scroll: ScrollHandle,
    answer: Option<oneshot::Sender<Option<&'static str>>>,
    _subscriptions: [Subscription; 2],
}

impl Dialog {
    #[expect(clippy::too_many_arguments, reason = "called in one place")]
    fn new(
        parent: AnyWindowHandle,
        title: SharedString,
        below: Below,
        body: AnyView,
        most: Pixels,
        answer: oneshot::Sender<Option<&'static str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (choices, own) = match below {
            Below::Choices(choices) => (choices, None),
            Below::Own(buttons) => (vec![], Some(buttons)),
        };
        let choices: Vec<_> = choices.into_iter().map(|c| (c, cx.focus_handle())).collect();
        let cancel = cx.focus_handle();
        // A form has put the focus into its first field already.
        if window.focused(cx).is_none() {
            main(&choices).map_or(&cancel, |(_, focus)| focus).focus(window, cx);
        }
        let this = window.window_handle();
        let gone = cx.on_release(move |_, cx| {
            free(parent.window_id(), Some(this), cx);
            cx.defer(move |cx| {
                // A parent that is closed needs neither.
                gpui::if_there(parent.update(cx, |_, w, _| {
                    w.refresh();
                    w.activate_window();
                }));
            });
        });
        let orphan = cx.on_window_closed(move |cx, closed| {
            if closed == parent.window_id() {
                windows::close_window(this, cx);
            }
        });
        Self {
            title,
            body,
            own,
            choices,
            cancel,
            most,
            scroll: ScrollHandle::new(),
            answer: Some(answer),
            _subscriptions: [gone, orphan],
        }
    }

    fn finish(&mut self, choice: Option<&'static str>, window: &mut Window) {
        if let Some(answer) = self.answer.take() {
            // Whoever asked may have stopped waiting.
            if answer.send(choice).is_err() {
                log::debug!("nobody waits for the answer any more");
            }
        }
        window.remove_window();
    }

    fn confirm(&mut self, window: &mut Window) {
        if self.own.is_some() {
            return;
        }
        if self.cancel.is_focused(window) {
            return self.finish(None, window);
        }
        let focused = self.choices.iter().find(|(_, f)| f.is_focused(window));
        if let Some(id) = focused.or(main(&self.choices)).map(|(c, _)| c.id) {
            self.finish(Some(id), window);
        }
    }

    fn buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let gap = Theme::get(cx).space.s2;
        let cancel = Button::new("cancel", Kind::Quiet, t("dialog-cancel"))
            .track_focus(&self.cancel)
            .on_click(cx.listener(|d, _, window, _| d.finish(None, window)));
        // The main button stands last.
        let choices = self.choices.iter().enumerate().rev().map(|(i, (choice, focus))| {
            let id = choice.id;
            let kind = match (choice.destroys, i) {
                (true, 0) => Kind::Destroy,
                (true, _) => Kind::Danger,
                (false, 0) => Kind::Main,
                (false, _) => Kind::Ordinary,
            };
            Button::new(id, kind, choice.label.clone())
                .track_focus(focus)
                .on_click(cx.listener(move |d, _, window, _| d.finish(Some(id), window)))
        });
        let choices: Vec<_> = choices.collect();
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .justify_end()
            .gap(gap)
            .child(cancel)
            .children(choices)
    }
}

/// The button for Enter: the first, but never one that destroys something.
fn main(choices: &[(Choice, FocusHandle)]) -> Option<&(Choice, FocusHandle)> {
    choices.first().filter(|(c, _)| !c.destroys)
}

impl Render for Dialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let bar = theme.layout.title_bar_height;
        let heading = heard("title", self.title.clone())
            .text_size(theme.text.subtitle.size)
            .line_height(theme.text.subtitle.line)
            .font_weight(FontWeight::SEMIBOLD);
        // The body gives way when the display is too low for all of it.
        let body = div()
            .id("body")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .min_h(px(0.0))
            // The window is as high as this, and the buttons stand below: neither moves while a mouse button is down.
            .child(Still::new("dialog-body", self.body.clone()));
        let buttons = match &self.own {
            Some(own) => own.clone().into_any_element(),
            None => self.buttons(cx).into_any_element(),
        };
        let content = div()
            .relative()
            .flex()
            .flex_col()
            .gap(theme.space.s3)
            .max_h(self.most - bar)
            .px(theme.space.s6)
            .pb(theme.space.s6)
            .pt(theme.space.s2)
            .child(heading)
            .child(body)
            .child(div().flex_none().pt(theme.space.s3).child(buttons))
            .vertical_scrollbar(&self.scroll)
            .on_prepaint(move |bounds, window, cx| {
                // The window is as high as its content. A second time changes nothing.
                let (wanted, now) = (bounds.size.height.ceil() + bar, window.viewport_size());
                if (wanted - now.height).abs() > px(0.5) {
                    window.defer(cx, move |w, _| w.resize(size(now.width, wanted)));
                }
            });
        div()
            .size_full()
            .key_context(if self.own.is_some() { "PaddockDialog own" } else { CONTEXT })
            .when(self.own.is_some(), |d| d.track_focus(&self.cancel))
            .on_action(cx.listener(|d, _: &Confirm, window, _| d.confirm(window)))
            .on_action(cx.listener(|d, _: &Cancel, window, _| d.finish(None, window)))
            .child(Frame::new("").without_controls().child(content))
    }
}

/// What every dialog of the program needs, once.
fn once(cx: &mut App) {
    struct Bound;
    impl Global for Bound {}
    if !cx.has_global::<Bound>() {
        cx.set_global(Bound);
        cx.bind_keys([
            KeyBinding::new("enter", Confirm, Some("PaddockDialog && !own")),
            // In a view with its own buttons, Enter is a click on the button that has the focus. This part knows none of them.
            KeyBinding::new("enter", Confirm, Some("(PaddockDialog && own) > Input")),
            KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        ]);
        // A window that waits hears no key. The dialog doesn't always get the focus back: Wayland may refuse it. Every key of every window
        // passes here before anything else hears it.
        cx.intercept_keystrokes(|_, window, cx| {
            if focus_blocking(window.window_handle().window_id(), cx) {
                cx.stop_propagation();
            }
        })
        .detach();
    }
}

/// Keeps the dialog above its parent and moves it along, as macOS does for child windows.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "both windows are alive, because GPUI has them borrowed, and this is the main thread"
)]
fn keep_above(parent: AnyWindowHandle, dialog: &Window, cx: &mut App) {
    use objc2_app_kit::NSWindowOrderingMode;
    let Some(child) = windows::ns_window(dialog) else { return };
    // conformance: dropped-error — a parent that closed just now has no window to stand above
    if let Ok(Some(parent)) = parent.update(cx, |_, w, _| windows::ns_window(w)) {
        unsafe { parent.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
    }
}

/// Keeps the dialog above its parent and hides it with it, as Windows does for a window with an owner.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "both windows are alive, because GPUI has them borrowed, and belong to this thread"
)]
pub(crate) fn keep_above(parent: AnyWindowHandle, dialog: &Window, cx: &mut App) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_HWNDPARENT, SetWindowLongPtrW};
    let Some(child) = windows::hwnd(dialog) else { return };
    // conformance: dropped-error — a parent that closed just now can't be the owner
    if let Ok(Some(owner)) = parent.update(cx, |_, w, _| windows::hwnd(w)) {
        unsafe { SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner as isize) };
    }
}

/// On Linux `WindowKind::Dialog` does it.
#[cfg(not(any(target_os = "macos", windows)))]
fn keep_above(_: AnyWindowHandle, _: &Window, _: &mut App) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_has_room_for_its_whole_share_wherever_its_parent_stands() {
        let monitor = |y, height| {
            let work = Rect {
                x: 0.0,
                y,
                width: 1280.0,
                height,
            };
            Some(Monitor { work, scale: 2.0 })
        };
        for (y, height, placed, stands, most) in [
            (25.0, 1000.0, 100.0, 100.0, 750.0),
            (25.0, 1000.0, 275.0, 275.0, 750.0),
            (25.0, 1000.0, 900.0, 275.0, 750.0),
            // A form of 600 px on a small display, and one on a display above the main one.
            (0.0, 800.0, 420.0, 200.0, 600.0),
            (-1080.0, 1080.0, -300.0, -810.0, 810.0),
        ] {
            assert_eq!(room(placed, monitor(y, height)), (stands, px(most)), "{y} {height} {placed}");
        }
        assert_eq!(room(900.0, None), (900.0, Pixels::MAX));
    }
}
