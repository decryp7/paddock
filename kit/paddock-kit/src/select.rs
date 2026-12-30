//! Text that a person may select and copy: a path, an address, the reason of an error. All other text of a window can't be selected, as in
//! the system's own programs.

use crate::menu::{self, Entry};
use crate::text::t;
use gpui::{
    App, ClipboardItem, ElementId, FocusHandle, Global, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    RenderOnce, SharedString, Styled, Subscription, Window, WindowId, div,
};
use gpui_kit::base::{SelectableText, TextSelection, TextSelectionEvent, TextSelectionHandle};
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
    /// What is selected of this text.
    part: TextSelectionHandle,
    _changes: [Subscription; 2],
}

impl Kept {
    fn new(text: SharedString, window: &mut Window, cx: &mut App) -> Self {
        let (focus, part) = (cx.focus_handle(), TextSelectionHandle::new(text, cx));
        let (takes, this, shown) = (focus.clone(), part.entity_id(), window.window_handle());
        let selected = move |event: &TextSelectionEvent, cx: &mut App| {
            let TextSelectionEvent::SelectionChanged(now) = event else {
                return;
            };
            let happened = match now {
                None => Happened::Gone,
                Some(now) if !now.is_selecting() => Happened::Stands,
                Some(now) if now.cursor().entity_id() == Some(this) => Happened::DragsHere,
                Some(_) => Happened::DragsElsewhere,
            };
            // A window that closes needs no keyboard.
            crate::if_there(shown.update(cx, |_, window, cx| {
                let keyboard = match window.focused(cx) {
                    None => Keyboard::Nowhere,
                    Some(focus) if focus == takes => Keyboard::Here,
                    Some(_) => Keyboard::Elsewhere,
                };
                if takes_keyboard(happened, keyboard) {
                    takes.focus(window, cx);
                }
            }));
        };
        Self {
            focus,
            menu: None,
            _changes: [part.refresh_window_on_change(window, cx), part.subscribe(selected, cx)],
            part,
        }
    }
}

/// What GPUI Kit tells one text about the selection. It tells it also when the window is only drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Happened {
    /// Somebody drags, wherever it began, and the pointer is in this text.
    DragsHere,
    /// Somebody drags, and the pointer is in another text or beside all.
    DragsElsewhere,
    /// Nobody drags. The button went up, or the selected words were drawn, perhaps at another place.
    Stands,
    /// Nothing of this text is selected any more.
    Gone,
}

/// Where the keyboard is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keyboard {
    Here,
    /// In a field or a list, for example.
    Elsewhere,
    Nowhere,
}

/// Whether a text takes the keyboard. Only the person's own act on the text does that, never something that is drawn. A press on the text is
/// such an act too: there GPUI itself gives it the keyboard, as to everything that can have it.
fn takes_keyboard(happened: Happened, keyboard: Keyboard) -> bool {
    happened == Happened::DragsHere && keyboard != Keyboard::Here
}

impl RenderOnce for Selectable {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let place = place(window, cx);
        let id = ElementId::NamedChild(self.id.clone().into(), nth(self.id, window, cx).to_string().into());
        let text = self.text.clone();
        let kept = window.use_keyed_state(id.clone(), cx, |window, cx| Kept::new(text, window, cx));
        let (focus, part, menu) = kept.read_with(cx, |kept, _| (kept.focus.clone(), kept.part.clone(), menu::shown(&kept.menu)));
        let here = part.clone();
        let words = self.text.clone();
        div()
            .debug_selector(move || words.to_string())
            .track_focus(&focus)
            .cursor_text()
            .on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, window, cx| {
                let text = TextSelection::selected_text(window, cx);
                // The menu belongs to this text, so it copies nothing that is selected only elsewhere.
                let nothing = text.is_empty() || here.snapshot(cx).is_none();
                let copy = move |_: &mut Window, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                kept.update(cx, |kept, cx| {
                    let entries = [Entry::new(t("select-copy"), copy).off(nothing)];
                    menu::open(entries, menu::At::Point(e.position), None, |kept| &mut kept.menu, kept, window, cx);
                });
                cx.stop_propagation();
            })
            .child(SelectableText::with_handle(id, part, self.text).document_order(place))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_persons_own_act_takes_the_keyboard() {
        use Happened::{DragsElsewhere, DragsHere, Gone, Stands};
        use Keyboard::{Elsewhere, Here, Nowhere};
        let table = [
            (DragsHere, Elsewhere, true),
            (DragsHere, Nowhere, true),
            (DragsHere, Here, false),
            (DragsElsewhere, Elsewhere, false),
            (DragsElsewhere, Nowhere, false),
            (DragsElsewhere, Here, false),
            (Stands, Elsewhere, false),
            (Stands, Nowhere, false),
            (Stands, Here, false),
            (Gone, Elsewhere, false),
            (Gone, Nowhere, false),
            (Gone, Here, false),
        ];
        for (happened, keyboard, takes) in table {
            assert_eq!(takes_keyboard(happened, keyboard), takes, "{happened:?}, {keyboard:?}");
        }
    }
}
