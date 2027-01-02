//! The small window at the icon. It closes when the person goes elsewhere.

#[cfg(windows)]
mod edge;

use super::{Place, Tray, now};
use crate::screens;
use crate::windows::{self, By, OpenError};
use gpui::base::Root;
use gpui::press::Clicks;
use gpui::theme::Theme;
use gpui::{
    AnyView, App, AppContext, Context, FocusHandle, Global, InteractiveElement, IntoElement, KeyBinding, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, WindowBackgroundAppearance, WindowKind, WindowOptions, actions, div,
    transparent_black,
};
use paddock_window::popover::{
    BlurAction, GraceEnd, MAX_HEIGHT, Rect, blur_action, blur_grace_for, click_closes, fit_height, fit_width, grace_end, is_shell_class,
    place,
};
use std::time::{Duration, Instant};

actions!(popover, [Leave]);

const CONTEXT: &str = "Popover";
pub(super) const NAME: &str = "tray";

type Build = Box<dyn Fn(&mut Window, &mut App) -> AnyView>;

/// What the popover shows. It is as high as that, up to a share of the display.
pub struct Popover {
    /// Its width.
    pub width: f64,
    /// Makes the view, each time it opens.
    pub build: Build,
}

pub(super) struct State {
    /// Since when it is there; `None` while it isn't.
    shown: Option<Instant>,
    closed: Option<Instant>,
    /// The item that it stands or stood at.
    item: Option<String>,
    /// How long after opening a lost focus may come from the system and not from the person.
    grace: Duration,
    /// The class of the window that has the focus of the system, where the system says it.
    foreground: fn() -> Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            shown: None,
            closed: None,
            item: None,
            grace: blur_grace_for(std::env::consts::OS),
            foreground: super::native::foreground,
        }
    }
}

/// A click on the icon, or on this item: opens it, or closes it. From one item to another it goes along.
pub(super) fn toggle(item: Option<&str>, cx: &mut App) {
    let at = now(cx);
    let state = &cx.global::<Tray>().popover;
    let (same, shown) = (state.item.as_deref() == item, state.shown.is_some());
    // This click may have taken the focus from it, and then it closed already.
    let closed = click_closes(state.closed.map(|c| at.saturating_duration_since(c)));
    if shown {
        close_popover(cx);
    }
    if same && (shown || closed) {
        return;
    }
    let item = item.map(String::from);
    if shown {
        // The old window has to be gone: whatever closes it would close the new one.
        return cx.defer(move |cx| open(item, cx));
    }
    open(item, cx);
}

fn open(item: Option<String>, cx: &mut App) {
    let at = now(cx);
    let tray = cx.global_mut::<Tray>();
    tray.popover.item = item;
    let program = tray.program.clone();
    let place = tray.icon.place(tray.popover.item.as_deref());
    let width = program.popover.as_ref().map(|p| p.width);
    let Some((options, below)) = place.zip(width).and_then(|(icon, width)| options(icon, width, cx)) else {
        log::info!("the system doesn't say where the tray icon is: the main window opens instead of the popover");
        return windows::for_a_person(By::Icon, cx, |cx| (program.show)(cx));
    };
    once(cx);
    cx.global_mut::<Tray>().popover.shown = Some(at);
    let of = program.clone();
    #[cfg(any(target_os = "macos", windows))]
    let edge = system_edge(&options);
    let showing = windows::show(NAME, options, cx, move |window, cx| {
        #[cfg(any(target_os = "macos", windows))]
        set_system_edge(edge, window);
        let content = of.popover.as_ref().map(|p| (p.build)(window, cx));
        cx.new(|cx| Body::new(content, below, window, cx))
    });
    cx.spawn(async move |cx| {
        // Why it failed is in the log.
        if !matches!(showing.await, Ok(_) | Err(OpenError::Closed)) {
            cx.update(|cx| {
                cx.global_mut::<Tray>().popover.shown = None;
                windows::for_a_person(By::Icon, cx, |cx| (program.show)(cx));
            });
        }
    })
    .detach();
}

/// Closes the popover, for a button in it that leads elsewhere.
pub fn close_popover(cx: &mut App) {
    let at = now(cx);
    let state = &mut cx.global_mut::<Tray>().popover;
    if state.shown.take().is_some() {
        state.closed = Some(at);
        windows::close(NAME, cx);
    }
}

/// How the window opens, and whether below the icon.
///
/// GPUI can't move a window later. So this one is as high as it may ever be, nothing is seen of what the content leaves free, and the
/// content stands at the icon's end.
fn options(icon: Place, width: f64, cx: &App) -> Option<(WindowOptions, bool)> {
    let screen = screens::of_display(icon.display, cx)?;
    let work = screen.monitor.work;
    let (width, height) = (fit_width(width), fit_height(MAX_HEIGHT, work.height));
    let monitor = Rect {
        x: work.x,
        y: work.y,
        w: work.width,
        h: work.height,
    };
    let (x, y, below) = place(icon.rect, (width, height), Some(monitor), std::env::consts::OS);
    let at = screens::window_bounds(paddock_dialogs::placement::Rect { x, y, width, height });
    let options = WindowOptions {
        window_bounds: Some(at),
        display_id: Some(screen.id),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: CLEAR,
        ..Default::default()
    };
    Some((options, below))
}

/// A window of which only the content is seen.
#[cfg(not(windows))]
const CLEAR: WindowBackgroundAppearance = WindowBackgroundAppearance::Transparent;
/// GPUI clears this one like a transparent window. For `Transparent` it also has Windows draw a tinted layer behind the whole window
/// (<https://github.com/zed-industries/gpui/issues/172>), and taking that away again can leave the window empty. Here it asks only for a material,
/// and [`edge::take_off`] takes that away. When GPUI leaves the layer out, `Transparent` is right here too.
#[cfg(windows)]
const CLEAR: WindowBackgroundAppearance = WindowBackgroundAppearance::MicaBackdrop;

/// Whether the system may draw its own edge around the window: on macOS a shadow, and since macOS 26 a thin rim with it; on Windows a frame
/// with a shadow.
///
/// It goes around the whole window, also around what the content leaves free.
#[cfg(any(target_os = "macos", windows, all(test, feature = "test-support")))]
fn system_edge(options: &WindowOptions) -> bool {
    options.window_background == WindowBackgroundAppearance::Opaque
}

#[cfg(target_os = "macos")]
fn set_system_edge(edge: bool, window: &Window) {
    if let Some(window) = windows::ns_window(window) {
        window.setHasShadow(edge);
    }
}

#[cfg(windows)]
fn set_system_edge(edge: bool, window: &Window) {
    if let Some(window) = windows::hwnd(window).filter(|_| !edge) {
        edge::take_off(window);
    }
}

fn once(cx: &mut App) {
    struct Bound;
    impl Global for Bound {}
    if !cx.has_global::<Bound>() {
        cx.set_global(Bound);
        cx.bind_keys([KeyBinding::new("escape", Leave, Some(CONTEXT))]);
    }
}

/// The root of the window.
struct Body {
    content: Option<AnyView>,
    below: bool,
    focus: FocusHandle,
    /// Runs until it is clear who took the focus.
    waits: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl Body {
    fn new(content: Option<AnyView>, below: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        if window.focused(cx).is_none() {
            focus.focus(window, cx);
        }
        // GPUI Kit paints the whole window otherwise.
        window.defer(cx, |window, cx| {
            if let Some(root) = window.root::<Root>().flatten() {
                root.update(cx, |root, _| {
                    root.style().background = Some(transparent_black().into());
                });
            }
        });
        let focused = cx.observe_window_activation(window, |body, window, cx| body.focus_changed(window, cx));
        // The system closed it.
        let gone = cx.on_release(|_, cx| close_popover(cx));
        Self {
            content,
            below,
            focus,
            waits: None,
            _subscriptions: [focused, gone],
        }
    }

    fn focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            return;
        }
        let state = &cx.global::<Tray>().popover;
        let Some(shown) = state.shown else { return };
        let (since, grace, foreground) = (now(cx).saturating_duration_since(shown), state.grace, state.foreground);
        match blur_action(since, grace) {
            BlurAction::Close => close_popover(cx),
            BlurAction::Keep => {
                // clock: matter — the moment after the opening, in which a lost focus counts for nothing, is over; the popover then closes or stays
                let over = cx.background_executor().timer(grace.saturating_sub(since));
                self.waits = Some(cx.spawn_in(window, async move |_, cx| {
                    over.await;
                    // The only failure is that the popover is closed.
                    gpui::if_there(cx.update(|window, cx| {
                        let shell = foreground().is_some_and(|class| is_shell_class(&class));
                        match grace_end(window.is_window_active(), shell) {
                            GraceEnd::Stay => {}
                            GraceEnd::Refocus => window.activate_window(),
                            GraceEnd::Close => close_popover(cx),
                        }
                    }));
                }));
            }
        }
    }
}

impl Render for Body {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let card = div()
            .debug_selector(|| "popover".into())
            .id("popover")
            .w_full()
            .max_h_full()
            .occlude()
            .overflow_y_scroll()
            .rounded(theme.radius.popover)
            .border_1()
            .border_color(theme.colors.border_strong)
            .bg(theme.colors.surface_1)
            .text_color(theme.colors.text)
            .p(theme.space.s4)
            .children(self.content.clone());
        let free = div().debug_selector(|| "free".into()).flex_1();
        let body = div()
            .id("around")
            .size_full()
            .flex()
            .flex_col()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &Leave, _, cx| close_popover(cx))
            // Whoever clicks beside the card means what is behind.
            .clicks("close", |_, _, cx| close_popover(cx))
            .child(gpui::focus::base(window, cx));
        if self.below {
            body.child(card).child(free)
        } else {
            body.child(free).child(card)
        }
    }
}

/// Plays the system `os` in a test, whichever runs it. Windows may take the focus back just after the popover opened; `foreground` is the
/// class of the window that has it.
#[cfg(feature = "test-support")]
pub fn like(os: &str, foreground: fn() -> Option<String>, cx: &mut App) {
    let state = &mut cx.global_mut::<Tray>().popover;
    state.grace = blur_grace_for(os);
    state.foreground = foreground;
}

#[cfg(all(test, feature = "test-support"))]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_system_draws_no_edge_around_what_the_card_leaves_free(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let display = cx.primary_display().unwrap().id();
            let rect = Rect {
                x: 500.0,
                y: 0.0,
                w: 30.0,
                h: 24.0,
            };
            let (popover, _) = options(Place { display, rect }, 300.0, cx).unwrap();
            assert!(!system_edge(&popover));
            // With this one Windows would draw a tinted layer behind the whole window (`CLEAR`).
            #[cfg(windows)]
            assert_ne!(popover.window_background, WindowBackgroundAppearance::Transparent);
            // A window that is painted whole keeps it.
            assert!(system_edge(&crate::frame::window_options()));
        });
    }
}
