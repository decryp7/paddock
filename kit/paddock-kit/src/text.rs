//! The kit's own texts. They stand in `texts.toml`, so that a second language stays possible.

use gpui::accesskit::Role;
use gpui::{Div, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement, div};
use std::collections::BTreeMap;
use std::sync::LazyLock;

#[expect(
    clippy::expect_used,
    reason = "the file is part of the program and a test reads it: a fault in it is a fault in the program"
)]
static TEXTS: LazyLock<BTreeMap<String, SharedString>> =
    LazyLock::new(|| toml::from_str(include_str!("texts.toml")).expect("texts.toml is readable"));

/// The text with this id. For an unknown id it gives the id itself and says so in the log; a test finds such an id in the kit's code.
pub fn t(id: &str) -> SharedString {
    TEXTS.get(id).cloned().unwrap_or_else(|| {
        log::error!("texts.toml has no text {id:?}");
        id.to_owned().into()
    })
}

/// Text that a screen reader hears as well. Plain text has no place in what GPUI tells it, only text with a name of its own in the window.
pub fn heard(id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    let seen = text.clone();
    // A test finds it by its words.
    let named = div().id(id).debug_selector(move || seen.to_string());
    named.role(Role::Label).aria_label(text.clone()).child(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use std::path::Path;

    /// The ids in the kit's code: what stands in quotes behind `t(`.
    fn used(folder: &Path, ids: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                used(&path, ids);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let code = std::fs::read_to_string(&path).unwrap();
                let calls = code
                    .match_indices("t(\"")
                    .filter(|(at, _)| !code[..*at].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
                ids.extend(calls.map(|(at, _)| code[at + 3..].split('"').next().unwrap_or_default().to_owned()));
            }
        }
    }

    #[test]
    fn every_text_is_there_and_is_used() {
        let mut ids = Vec::new();
        for package in ["paddock-kit", "paddock-desktop"] {
            used(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(package).join("src"),
                &mut ids,
            );
        }
        ids.sort();
        ids.dedup();
        assert!(!ids.is_empty(), "the search found no text at all");
        assert_eq!(ids, TEXTS.keys().cloned().collect::<Vec<_>>());
    }
}
