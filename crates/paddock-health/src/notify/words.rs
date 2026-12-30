//! Text for the person's eyes.

use serde::{Deserialize, Serialize};
use std::fmt;

/// What a message says to the person: its title or its text. It may hold the name of a file, so the log can't take it: there is no `Display`,
/// and `Debug` gives only its length. A log line about a message names its cause and its kind.
/// [`super::window`] makes the cause from the title: no line may name that one.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Words(String);

impl Words {
    /// The text, to draw it, to hand it to the system or to store it. Never for a log line.
    pub fn shown(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<T: Into<String>> From<T> for Words {
    fn from(text: T) -> Self {
        Self(text.into())
    }
}

impl PartialEq<&str> for Words {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl fmt::Debug for Words {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Words({} characters)", self.0.chars().count())
    }
}

#[cfg(test)]
mod tests {
    use super::super::centre::{NewNotice, NoticeAction, NoticeLink, NoticeScope, NoticeSeverity};
    use super::super::os::{ActionLabels, toast_for};
    use super::*;

    /// Says whether a type has a `Display`: the own constant goes before the trait's.
    struct Asked<T>(std::marker::PhantomData<T>);

    trait Without {
        const DISPLAYS: bool = false;
    }

    impl<T> Without for Asked<T> {}

    impl<T: fmt::Display> Asked<T> {
        const DISPLAYS: bool = true;
    }

    #[test]
    fn the_log_can_take_nothing_that_a_message_says() {
        const { assert!(Asked::<String>::DISPLAYS && !Asked::<Words>::DISPLAYS) };
        let new = NewNotice::new(
            "open:x",
            "app",
            NoticeSeverity::Error,
            "secret title",
            NoticeScope::App,
        )
        .body("secret body")
        .primary(NoticeAction::new("open").arg("path", "secret argument"))
        .link(NoticeLink {
            path: Some("secret path".into()),
            ..NoticeLink::default()
        });
        let mut centre = super::super::centre::Centre::new(1);
        let posted = centre.post(new.clone(), super::super::centre::NoticeId(1), 0);
        let toast = toast_for(&posted.notice, &ActionLabels::empty());
        for text in [
            format!("{new:?}"),
            format!("{posted:?}"),
            format!("{toast:?}"),
        ] {
            assert!(!text.contains("secret"), "{text}");
            assert!(text.contains("open:x"), "{text}");
        }
    }

    /// The file of the messages and the wire stay as they were.
    #[test]
    fn it_is_stored_as_plain_text() {
        let words = Words::from("a \"b\"");
        let text = serde_json::to_string(&words).unwrap();
        assert_eq!(text, r#""a \"b\"""#);
        assert_eq!(serde_json::from_str::<Words>(&text).unwrap(), words);
    }
}
