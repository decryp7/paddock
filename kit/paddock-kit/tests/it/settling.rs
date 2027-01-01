//! When a control can be used again.

use gpui::settling::Settling::{self, AtRest, Reads, Sent};

fn after(mut from: Settling, what: fn(&mut Settling)) -> Settling {
    what(&mut from);
    from
}

/// Every state with everything that can happen.
#[test]
fn each_event_leads_to_one_state() {
    type Event = (&'static str, fn(&mut Settling), [Settling; 3]);
    let events: [Event; 4] = [
        ("the person changes it", |s| _ = s.begins(), [Sent, Sent, Reads]),
        ("the change is answered", Settling::answered, [AtRest, Reads, Reads]),
        ("a reading ends", Settling::was_read, [AtRest, Sent, AtRest]),
        ("the other program is gone", Settling::is_lost, [AtRest, AtRest, AtRest]),
    ];
    for (name, event, leads_to) in events {
        assert_eq!([AtRest, Sent, Reads].map(|from| after(from, event)), leads_to, "{name}");
    }
}

#[test]
fn only_a_control_at_rest_sends_a_change() {
    let sends = |mut from: Settling| from.begins();
    assert_eq!([AtRest, Sent, Reads].map(sends), [true, false, false]);
    assert_eq!([AtRest, Sent, Reads].map(Settling::is_at_rest), [true, false, false]);
}
