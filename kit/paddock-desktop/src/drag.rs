//! Following the pointer while something is dragged.

use gpui::{
    Context, DispatchPhase, Div, Entity, InteractiveElement, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Styled, canvas,
    div,
};

/// A layer over everything, for as long as `who` is dragged: other parts would take the pointer. It hears the pointer also outside the
/// window. `to` gets each place of the pointer, `end` is called when the button goes up, also when that happened where nobody heard it.
#[expect(dead_code, reason = "the board uses it, and lands next")]
pub(crate) fn follow<T: 'static>(who: Entity<T>, to: fn(&mut T, Point<Pixels>, &mut Context<T>), end: fn(&mut T, &mut Context<T>)) -> Div {
    let hear = canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let moved = who.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    moved.update(cx, |who, cx| match event.pressed_button {
                        Some(_) => to(who, event.position, cx),
                        // The button went up where nobody heard it.
                        None => end(who, cx),
                    });
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    who.update(cx, end);
                }
            });
        },
    );
    div().absolute().inset_0().occlude().child(hear)
}
