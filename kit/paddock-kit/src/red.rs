//! Only on this branch: each guard can be taken out by its name, and its test has to notice that.

/// Whether this guard is out.
pub fn red(name: &str) -> bool {
    std::env::var("PADDOCK_RED").is_ok_and(|out| out == name)
}
