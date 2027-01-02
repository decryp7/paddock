//! A change that the person made, until the program shows what came of it.
//!
//! What they click next belongs to the new value. So a control is usable only when it shows the newest known value and no change of it is on
//! its way. Here that is one rule for all pages; only what changes is off, never the whole page.

/// Where a change stands. Every way leads back to rest, the failures too, so nothing stays off for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Settling {
    /// Nothing is on its way.
    #[default]
    AtRest,
    /// The change is sent and not answered yet.
    Sent,
    /// The change was answered, and the value is being read.
    Reads,
}

impl Settling {
    /// Whether the control can be used.
    pub fn is_at_rest(self) -> bool {
        self == Self::AtRest
    }

    /// The person changes it. `false`: an earlier change is still on its way, and this one must not be sent.
    #[must_use]
    pub fn begins(&mut self) -> bool {
        let may = self.is_at_rest();
        if may {
            *self = Self::Sent;
        }
        may
    }

    /// The change was answered, with an error too: after a lost connection nobody knows whether it was made. So the value is read again each
    /// time before the control is on. Who gives a change up ([`Settling::is_lost`]) drops its task, so that no late answer comes here.
    pub fn answered(&mut self) {
        if *self == Self::Sent {
            *self = Self::Reads;
        }
    }

    /// A reading ended, with a value or without one. One that ends before the change is answered counts for nothing. One
    /// that began before the answer is just as old: the page drops it when it asks anew.
    pub fn was_read(&mut self) {
        if *self == Self::Reads {
            *self = Self::AtRest;
        }
    }

    /// Nobody can answer any more: the other program is gone, or the question was given up.
    pub fn is_lost(&mut self) {
        *self = Self::AtRest;
    }
}
