//! Test support for other crates, behind the `testing` feature (never in a shipped build).

pub mod endings;

thread_local! {
    /// Whether a child that is ended on this thread has ended is not known, whatever has become of it.
    pub static STAYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
