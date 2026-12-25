//! What the tests of several parts need.

use super::*;
use crate::mask::Secrets;

pub(super) fn kept() -> Keep {
    Keep::Masked(Secrets::default())
}

pub(super) fn end() -> RunEnd {
    RunEnd {
        exit: 0,
        seconds: 1.0,
        hung: false,
        class: None,
        quiet_max_secs: None,
        held_secs: None,
    }
}
