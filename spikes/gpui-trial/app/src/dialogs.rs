//! Dialogs as windows: opened on the parent's display (Paddock's placement), as big as their content, blocking only their
//! parent. Enter answers with the main button (or the focused one), Escape cancels.
//!
//! GPUI's own `WindowKind::Dialog` is not used: on macOS it is a sheet of whichever window is the main one when it opens.

use crate::commands::Command;
use crate::screen;
use crate::theme::pd;
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Entity, FocusHandle, Focusable, Global, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, ParentElement, Render, SharedString, Styled, TaskExt, Window, WindowId, WindowOptions, actions, div, px, size,
};
use gpui_kit::base::ElementExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use paddock_dialogs::placement::place;
use std::collections::HashMap;

actions!(dialog, [Confirm, Cancel]);

const CONTEXT: &str = "PaddockDialog";
const WIDTH: f32 = 420.0;
const TITLE_BAR: f32 = paddock_dialogs::placement::TITLE_BAR as f32;

/// A question for the user. The first button is the main one.
pub struct Question {
    pub title: SharedString,
    pub message: SharedString,
    /// A text field with this value; its text comes with the answer.
    pub input: Option<String>,
    pub buttons: Vec<(&'static str, &'static str)>,
    /// The label of the button that answers nothing, when there is a choice.
    pub cancel: Option<&'static str>,
}

/// The button the user chose and the text of the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub button: &'static str,
    pub text: String,
}

type Done = Box<dyn FnOnce(Option<Answer>, &mut App)>;

/// The open dialogs, by the window each one blocks.
#[derive(Default)]
pub struct Dialogs {
    open: HashMap<WindowId, AnyWindowHandle>,
    /// Whether windows may take the focus (a self-test must not).
    pub take_focus: bool,
}

impl Global for Dialogs {}

pub fn init(take_focus: bool, cx: &mut App) {
    cx.set_global(Dialogs {
        take_focus,
        ..Default::default()
    });
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
    ]);
}

/// The dialog that blocks `window`.
pub fn blocking(window: WindowId, cx: &App) -> Option<AnyWindowHandle> {
    cx.global::<Dialogs>().open.get(&window).copied()
}

/// Brings the dialog that blocks `window` to the front; false when nothing blocks it.
pub fn focus_blocking(window: WindowId, cx: &mut App) -> bool {
    let Some(dialog) = blocking(window, cx) else { return false };
    if cx.global::<Dialogs>().take_focus {
        // A dialog that is closing right now needs no focus.
        let _ = dialog.update(cx, |_, w, _| w.activate_window());
    }
    true
}

/// Lies over a blocked window: it takes every click and gives the dialog the focus.
pub fn shield(window: &Window, cx: &App) -> Option<impl IntoElement + use<>> {
    let id = window.window_handle().window_id();
    blocking(id, cx)?;
    Some(
        div()
            .id("dialog-shield")
            .debug_selector(|| "dialog-shield".into())
            .absolute()
            .inset_0()
            .occlude()
            .bg(pd(cx).scrim.opacity(0.28))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                focus_blocking(id, cx);
            }),
    )
}

/// Asks in a window of its own; `done` gets `None` for Escape, the cancel button or the close button. A parent that already has
/// a dialog keeps it.
pub fn ask(parent: AnyWindowHandle, question: Question, cx: &mut App, done: impl FnOnce(Option<Answer>, &mut App) + 'static) {
    if focus_blocking(parent.window_id(), cx) {
        return;
    }
    let Ok((bounds, screen)) = parent.update(cx, |_, w, cx| (w.bounds(), screen::of_window(w, cx))) else {
        return;
    };
    let height = if question.input.is_some() { 170.0 } else { 130.0 };
    let at = place(
        Some(screen::rect(bounds)),
        screen.map(|s| s.monitor),
        None,
        (f64::from(WIDTH), height),
        (320.0, 100.0),
    );
    let take_focus = cx.global::<Dialogs>().take_focus;
    let options = WindowOptions {
        window_bounds: Some(screen::window_bounds(at.x, at.y, at.width, at.height + f64::from(TITLE_BAR))),
        display_id: screen.map(|s| s.id),
        focus: take_focus,
        is_resizable: false,
        is_minimizable: false,
        ..TitleBar::window_options()
    };
    let title = question.title.clone();
    crate::screen::open_window(options, cx, move |window, cx| {
        let handle = window.window_handle();
        cx.global_mut::<Dialogs>().open.insert(parent.window_id(), handle);
        window.set_window_title(&title);
        keep_above(parent, window, cx);
        // The parent draws its shield.
        let _ = parent.update(cx, |_, w, _| w.refresh());
        let view = cx.new(|cx| DialogView::new(parent, question, Box::new(done), window, cx));
        let closing = view.clone();
        window.on_window_should_close(cx, move |_, cx| {
            closing.update(cx, |v, cx| v.answer(None, cx));
            true
        });
        view
    })
    .detach_and_log_err(cx);
}

/// Keeps the dialog above its parent, and moves it along, as macOS does for child windows.
#[cfg(target_os = "macos")]
fn keep_above(parent: AnyWindowHandle, dialog: &Window, cx: &mut App) {
    use objc2_app_kit::NSWindowOrderingMode;
    let Some(child) = ns_window(dialog) else { return };
    let Ok(Some(parent)) = parent.update(cx, |_, w, _| ns_window(w)) else {
        return;
    };
    // SAFETY: both windows are alive (their GPUI windows are borrowed) and this is the main thread.
    unsafe { parent.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
}
/// Keeps the dialog above its parent, and hides it with it: Windows does so for a window with an owner.
#[cfg(windows)]
fn keep_above(parent: AnyWindowHandle, dialog: &Window, cx: &mut App) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_HWNDPARENT, SetWindowLongPtrW};
    let Some(child) = hwnd(dialog) else { return };
    let Ok(Some(owner)) = parent.update(cx, |_, w, _| hwnd(w)) else {
        return;
    };
    // SAFETY: both windows are alive (their GPUI windows are borrowed) and belong to this thread.
    unsafe { SetWindowLongPtrW(child as _, GWLP_HWNDPARENT, owner) };
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn keep_above(_: AnyWindowHandle, _: &Window, _: &mut App) {}

/// The system's window behind a GPUI window; `None` in tests, which have no window on the screen.
#[cfg(target_os = "macos")]
pub fn ns_window(window: &Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(h) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    // SAFETY: the handle is this live window's NSView, used on the main thread.
    let view: &objc2_app_kit::NSView = unsafe { h.ns_view.cast().as_ref() };
    view.window()
}

pub struct DialogView {
    parent: AnyWindowHandle,
    question: Question,
    input: Option<Entity<InputState>>,
    buttons: Vec<FocusHandle>,
    cancel: FocusHandle,
    done: Option<Done>,
}

impl DialogView {
    fn new(parent: AnyWindowHandle, question: Question, done: Done, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = question
            .input
            .clone()
            .map(|v| cx.new(|cx| InputState::new(window, cx).default_value(v)));
        let buttons: Vec<_> = question.buttons.iter().map(|_| cx.focus_handle().tab_stop(true)).collect();
        match (&input, buttons.first()) {
            (Some(i), _) => i.read(cx).focus_handle(cx).focus(window, cx),
            (None, Some(b)) => b.focus(window, cx),
            _ => {}
        }
        Self {
            parent,
            question,
            input,
            buttons,
            cancel: cx.focus_handle().tab_stop(true),
            done: Some(done),
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cancel.is_focused(window) {
            return self.finish(None, window, cx);
        }
        let ix = self.buttons.iter().position(|b| b.is_focused(window)).unwrap_or(0);
        self.finish(Some(ix), window, cx);
    }

    fn finish(&mut self, button: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.answer(button, cx);
        window.remove_window();
    }

    /// Frees the parent and hands the answer over; once. The caller closes the window.
    fn answer(&mut self, button: Option<usize>, cx: &mut Context<Self>) {
        let Some(done) = self.done.take() else { return };
        let text = self.input.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default();
        let answer = button
            .and_then(|ix| self.question.buttons.get(ix))
            .map(|(button, _)| Answer { button, text });
        let parent = self.parent;
        cx.global_mut::<Dialogs>().open.remove(&parent.window_id());
        cx.defer(move |cx| {
            let take_focus = cx.global::<Dialogs>().take_focus;
            // The parent may be gone by now (the app quits): then there is nothing to free.
            let _ = parent.update(cx, |_, w, _| {
                w.refresh();
                if take_focus {
                    w.activate_window();
                }
            });
            done(answer, cx);
        });
    }
}

impl Render for DialogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let mut footer = h_flex().w_full().justify_end().gap_2().pt_2();
        if let Some(label) = self.question.cancel {
            footer = footer.child(
                Button::new("dialog-cancel")
                    .label(label)
                    .track_focus(&self.cancel)
                    .on_click(cx.listener(|v, _, window, cx| v.finish(None, window, cx))),
            );
        }
        // The main button stands last, where macOS and Windows users look for it.
        for (ix, (id, label)) in self.question.buttons.iter().enumerate().rev() {
            let b = Button::new(*id)
                .label(*label)
                .track_focus(&self.buttons[ix])
                .on_click(cx.listener(move |v, _, window, cx| v.finish(Some(ix), window, cx)));
            footer = footer.child(if ix == 0 { b.primary() } else { b });
        }
        let content = v_flex()
            .w_full()
            .gap_3()
            .px_4()
            .pt_3()
            .pb_4()
            .child(div().text_color(t.text).line_height(px(19.0)).child(self.question.message.clone()))
            .children(self.input.as_ref().map(Input::new))
            .child(footer)
            .on_prepaint(|b, window, cx| {
                // The window is as high as its content; a second pass changes nothing.
                let wanted = b.size.height.ceil() + px(TITLE_BAR);
                let now = window.viewport_size();
                if (wanted - now.height).abs() > px(0.5) {
                    window.defer(cx, move |w, _| w.resize(size(now.width, wanted)));
                }
            });
        v_flex()
            .key_context(CONTEXT)
            .on_action(cx.listener(|v, _: &Confirm, window, cx| v.confirm(window, cx)))
            .on_action(cx.listener(|v, _: &Cancel, window, cx| v.finish(None, window, cx)))
            // The dialog's own window: Close means cancel, and other commands wait until it is answered.
            .on_action(cx.listener(|v, c: &Command, window, cx| match c.id.as_str() {
                crate::commands::CLOSE => v.finish(None, window, cx),
                paddock_menu::model::QUIT_COMMAND => cx.propagate(),
                _ => {}
            }))
            .size_full()
            .bg(t.surface_1)
            .child(
                TitleBar::new()
                    .window_controls(false)
                    .h(px(TITLE_BAR))
                    .child(div().font_weight(gpui::FontWeight::BOLD).child(self.question.title.clone())),
            )
            .child(content)
    }
}
