//! Following the pointer while something is dragged.

use gpui::{
    Context, DispatchPhase, Div, Entity, InteractiveElement, IntoElement, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Styled, Window, canvas, div,
};

/// A layer over everything, for as long as `who` is dragged: other parts would take the pointer. It hears the pointer also outside the
/// window. `to` gets each place of the pointer, `end` is called when the button goes up, also when that happened where nobody heard it.
pub(crate) fn follow<T: 'static>(
    who: Entity<T>,
    to: fn(&mut T, Point<Pixels>, &mut Window, &mut Context<T>),
    end: fn(&mut T, &mut Window, &mut Context<T>),
) -> Div {
    div().absolute().inset_0().occlude().child(hear(who, to, end, end))
}

/// Only hears the pointer: the parts below still get it. `up` is called when the button goes up, and `lost` when that happened where nobody
/// heard it.
pub(crate) fn hear<T: 'static>(
    who: Entity<T>,
    to: fn(&mut T, Point<Pixels>, &mut Window, &mut Context<T>),
    up: fn(&mut T, &mut Window, &mut Context<T>),
    lost: fn(&mut T, &mut Window, &mut Context<T>),
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let moved = who.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    moved.update(cx, |who, cx| match event.pressed_button {
                        Some(_) => to(who, event.position, window, cx),
                        // The button went up where nobody heard it.
                        None => lost(who, window, cx),
                    });
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    who.update(cx, |who, cx| up(who, window, cx));
                }
            });
        },
    )
}
