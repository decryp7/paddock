//! This process's environment as text: [`paddock_env::vars`] (the one implementation, skipping a variable that is not valid
//! Unicode instead of panicking like `std::env::vars`, which Clippy forbids) and [`var`] for a single one.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub use paddock_env::{vars, vars_skipping as skipping};

/// The variable `name` as text; `None` when it is not set. One whose value is not valid Unicode counts as not set, because nobody can use it
/// as text, and a line on standard error names it. `paddock_env::var` says that in the log, and this tool has none.
pub fn var(name: &str) -> Option<String> {
    text_or(std::env::var_os(name), || {
        paddock_cli::note(
            &mut std::io::stderr().lock(),
            &format!("warning: the value of the environment variable {name} is not valid Unicode, so it counts as not set"),
        );
    })
}

/// `value` as text; `skipped` is told that there is one which is none.
fn text_or(value: Option<std::ffi::OsString>, skipped: impl FnOnce()) -> Option<String> {
    let text = value?.into_string().ok();
    if text.is_none() {
        skipped();
    }
    text
}

/// A name or a value as a hash holds it: one that is not Unicode stands there in its escaped form. Left out, it would give the hash of an
/// environment without it.
fn whole(text: std::ffi::OsString) -> String {
    text.into_string().unwrap_or_else(|raw| format!("{raw:?}"))
}

/// The variable `name` for a hash: `None` only when it is not set. For one that is not Unicode a line on standard error says that a file or a
/// folder it names is not found.
pub fn env_text(name: &str) -> Option<String> {
    let value = std::env::var_os(name)?;
    if value.to_str().is_none() {
        paddock_cli::note(
            &mut std::io::stderr().lock(),
            &format!(
                "warning: the value of the environment variable {name} is not valid Unicode: the hash holds it in its escaped form, and what it names is not found"
            ),
        );
    }
    Some(whole(value))
}

/// This process's whole environment for a hash. [`vars`] is for whoever reads a setting.
pub fn env_pairs() -> Vec<(String, String)> {
    std::env::vars_os().map(|(name, value)| (whole(name), whole(value))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[cfg(unix)]
    fn not_unicode() -> OsString {
        std::os::unix::ffi::OsStringExt::from_vec(vec![b'B', 0xff, b'D'])
    }
    #[cfg(windows)]
    fn not_unicode() -> OsString {
        std::os::windows::ffi::OsStringExt::from_wide(&[0x42, 0xD800, 0x44])
    }

    #[test]
    fn a_value_that_is_no_text_counts_as_not_set_and_is_said() {
        let said = std::cell::Cell::new(0);
        let read = |value: Option<OsString>| text_or(value, || said.set(said.get() + 1));
        assert_eq!(read(Some("1".into())), Some("1".to_string()));
        assert_eq!(read(None), None);
        assert_eq!(said.get(), 0, "one that is not set needs no word");
        assert_eq!(read(Some(not_unicode())), None);
        assert_eq!(said.get(), 1);
    }

    #[test]
    fn a_value_that_is_no_text_stands_in_a_hash_in_its_escaped_form() {
        assert_eq!(whole("plain".into()), "plain");
        let odd = whole(not_unicode());
        assert!(!odd.is_empty() && odd != "BD", "{odd}");
    }
}
