//! A `StartTime` is an identity, not a clock time (decision 237, 2026-12-03). On Linux it is boot-relative ticks with a boot-id tag, so
//! a caller that read it as microseconds since the Unix epoch and compared it with the wall clock was wrong, and only Linux CI saw it
//! (twice: `paddock-throttle`'s probe and one test). The raw number is therefore only reachable as `identity_bits`; a clock time is
//! `wall_micros`; nothing is called `as_micros`.
//!
//! Doctests are off in this repository and a compile-fail test needs a second compiler run, so the test uses method resolution: an
//! inherent method beats a trait method of the same name, so `start.as_micros()` below resolves to the blanket trait's marker
//! exactly when `StartTime` has no inherent `as_micros`. Putting the old accessor back makes the call return a `u64` and the test fail.
//! The same probe on `identity_bits` and `wall_micros` is the positive control (ER-33): it sees an inherent method when there is one.

use paddock_proc::StartTime;
use std::any::{TypeId, type_name};

/// What a name that `StartTime` does not have resolves to.
struct NoSuchMethod;

/// The fallback each probed name has for every type; an inherent method of the same name wins over it.
trait Fallback {
    fn as_micros(&self) -> NoSuchMethod {
        NoSuchMethod
    }
    fn identity_bits(&self) -> NoSuchMethod {
        NoSuchMethod
    }
    fn wall_micros(&self) -> NoSuchMethod {
        NoSuchMethod
    }
}
impl<T> Fallback for T {}

fn is_missing<T: 'static>(_: &T) -> bool {
    TypeId::of::<T>() == TypeId::of::<NoSuchMethod>()
}

#[test]
fn a_start_time_has_identity_bits_and_wall_micros_and_no_accessor_called_micros() {
    let start = StartTime::from_identity_bits(7);

    // The probe sees the two accessors that exist, with the types the callers rely on.
    let identity = start.identity_bits();
    let wall = start.wall_micros();
    assert!(
        !is_missing(&identity) && !is_missing(&wall),
        "the probe must see an inherent method when there is one"
    );
    assert_eq!(type_name_of(&identity), type_name::<u64>());
    assert_eq!(type_name_of(&wall), type_name::<u64>());
    assert_eq!(identity, 7);

    // The old name resolves to the fallback: there is no such method on `StartTime`.
    assert!(
        is_missing(&start.as_micros()),
        "StartTime must have no `as_micros`: the raw identity looks like a time under that name (decision 237)"
    );
}

fn type_name_of<T>(_: &T) -> &'static str {
    type_name::<T>()
}
