//! The one place for a failure that comes back at every look: it is said once, not at every look.

use std::fmt::Display;

/// Remembers what a repeated look failed with last, so a log names each cause once instead of filling up with one line per look.
///
/// ```text
/// let mut failure = paddock_env::RepeatedFailure::default();
/// assert!(failure.note("no such file"));
/// assert!(!failure.note("no such file"));
/// failure.over();
/// assert!(failure.note("no such file"));
/// ```
#[derive(Debug, Default)]
pub struct RepeatedFailure(Option<String>);

impl RepeatedFailure {
    /// Remembers the failure of this look. The answer says whether it has to be said: it is the first one, or its cause is another than last
    /// time.
    pub fn note(&mut self, cause: impl Display) -> bool {
        let cause = cause.to_string();
        let new = self.0.as_ref() != Some(&cause);
        self.0 = Some(cause);
        new
    }

    /// A look worked: the next failure is said again.
    pub fn over(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::RepeatedFailure;

    #[test]
    fn a_failure_is_said_once_per_cause_and_again_after_a_look_that_worked() {
        let mut f = RepeatedFailure::default();
        assert_eq!(
            ["gone", "gone", "locked", "locked", "gone"].map(|why| f.note(why)),
            [true, false, true, false, true]
        );
        f.over();
        assert!(f.note("gone"));
    }
}
