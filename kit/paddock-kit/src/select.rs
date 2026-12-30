//! Text that a person may select and copy: a path, an address, the reason of an error. All other text of a window can't be selected, as in
//! the system's own programs.

use crate::menu::{self, Entry};
use crate::text::t;
use gpui::{
    App, ClipboardItem, ElementId, FocusHandle, Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    RenderOnce, SharedString, Styled, Window, WindowId, div,
};
use gpui_kit::base::{SelectableText, TextSelection};
use std::collections::HashMap;

/// The text. A drag that goes on into the next one selects both. Copy is in the menu of the right button, on its keys and in the menu bar.
/// It breaks into lines where there is no room, and a test finds it by its words.
pub fn selectable(id: impl Into<ElementId>, text: impl Into<SharedString>) -> impl IntoElement {
    Selectable {
        id: id.into(),
        text: text.into(),
    }
}

#[derive(IntoElement)]
struct Selectable {
    id: ElementId,
    text: SharedString,
}

/// What one text keeps from picture to picture.
struct Kept {
    /// The text takes the keyboard from chosen rows beside it, so that Copy means the text.
    focus: FocusHandle,
    menu: menu::Open,
}

impl RenderOnce for Selectable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let place = place(window, cx);
        let id = ElementId::NamedChild(self.id.clone().into(), nth(self.id, window, cx).to_string().into());
        let kept = window.use_keyed_state(id.clone(), cx, |_, cx| Kept {
            focus: cx.focus_handle(),
            menu: None,
        });
        let (focus, menu) = kept.read_with(cx, |kept, _| (kept.focus.clone(), menu::shown(&kept.menu)));
        let words = self.text.clone();
        div()
            .debug_selector(move || words.to_string())
            .track_focus(&focus)
            .cursor_text()
            .on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, window, cx| {
                let text = TextSelection::selected_text(window, cx);
                let nothing = text.is_empty();
                let copy = move |_: &mut Window, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                kept.update(cx, |kept, cx| {
                    let entries = [Entry::new(t("select-copy"), copy).off(nothing)];
                    menu::open(entries, menu::At::Point(e.position), None, |kept| &mut kept.menu, kept, window, cx);
                });
                cx.stop_propagation();
            })
            .child(SelectableText::new(id, self.text).document_order(place))
            .children(menu)
    }
}

/// How many texts with this id came before it in this picture. GPUI Kit keeps a selection by the id: two texts with one id, such as "not known"
/// twice in a list, would change each other's and draw the window again without end.
fn nth(id: ElementId, window: &mut Window, cx: &mut App) -> usize {
    let count = window.use_keyed_state(id, cx, |_, _| 0);
    let before = count.update(cx, |count, _| std::mem::replace(count, *count + 1));
    if before == 0 {
        // This comes after the picture.
        cx.defer(move |cx| count.update(cx, |count, _| *count = 0));
    }
    before
}

/// The place of a text among all that this picture of the window draws. What is copied from several has this order.
fn place(window: &Window, cx: &mut App) -> u64 {
    #[derive(Default)]
    struct Drawn(HashMap<WindowId, u64>);
    impl Global for Drawn {}

    let window = window.window_handle().window_id();
    let count = cx.default_global::<Drawn>().0.entry(window).or_default();
    *count += 1;
    let place = *count;
    if place == 1 {
        cx.defer(move |cx| {
            cx.default_global::<Drawn>().0.remove(&window);
        });
    }
    place
}
