//! Tells the person what couldn't be opened, and what helps. Whoever clicked a file and sees nothing of it needs to know why.

use crate::notices::{self, NewNotice, NoticeScope, NoticeSeverity};
use gpui::text::t;
use gpui::{App, SharedString};
use paddock_window::launch::{NotOpened, WhyNot};

const CAUSE: &str = "open:not-opened";
/// So many names of each kind are written out, and so many characters of a name: the rest of the text has to fit too.
const NAMES: usize = 3;
const NAME: usize = 40;

/// One message for all of them.
pub(crate) fn tell(not: &[NotOpened], cx: &mut App) {
    let Some((title, body)) = message(not) else { return };
    // What an earlier start was asked for is over: it isn't counted into this one.
    notices::resolve(CAUSE, cx);
    let new = NewNotice::new(CAUSE, notices::PROGRAM, NoticeSeverity::Error, title, NoticeScope::App);
    notices::post(new.body(body), cx);
}

/// Its title and its text.
fn message(not: &[NotOpened]) -> Option<(String, String)> {
    let title = match not {
        [] => return None,
        [NotOpened { name: Some(name), .. }] => t("open-not-one").replace("{name}", &short(name)),
        [_] => t("open-not-one-nameless").to_string(),
        many => t("open-not-some").replace("{count}", &many.len().to_string()),
    };
    let nameless = t("open-not-nameless");
    let mut kinds: Vec<(SharedString, Vec<&str>)> = Vec::new();
    for NotOpened { name, why } in not {
        let (words, name) = (words(*why), name.as_deref().unwrap_or(&nameless));
        match kinds.iter_mut().find(|(of, _)| *of == words) {
            Some((_, names)) => names.push(name),
            None => kinds.push((words, vec![name])),
        }
    }
    let kinds: Vec<String> = kinds.iter().map(|(words, names)| words.replace("{names}", &list(names))).collect();
    Some((title, kinds.join(" ")))
}

fn words(why: WhyNot) -> SharedString {
    match why {
        WhyNot::Elsewhere => t("open-not-elsewhere"),
        WhyNot::Damaged(_) => t("open-not-damaged"),
        WhyNot::NoLink => t("open-not-link"),
        WhyNot::Missing => t("open-not-found"),
        WhyNot::Unreachable => t("open-not-read"),
        WhyNot::TooMany => t("open-not-many"),
    }
}

fn list(names: &[&str]) -> String {
    let shown: Vec<String> = names.iter().take(NAMES).map(|n| short(n)).collect();
    let shown = shown.join(", ");
    match names.len().saturating_sub(NAMES) {
        0 => shown,
        more => t("open-not-more").replace("{count}", &more.to_string()).replace("{names}", &shown),
    }
}

fn short(name: &str) -> String {
    match name.char_indices().nth(NAME) {
        Some((end, _)) => format!("{}...", &name[..end]),
        None => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Files<'a> = &'a [(&'a str, WhyNot)];

    #[test]
    fn the_message_names_the_files_and_says_what_helps() {
        use WhyNot::{Damaged, Elsewhere, Missing, NoLink, TooMany, Unreachable};
        let long = "a".repeat(41);
        let cases: [(Files, &str, &str); 6] = [
            (
                &[("film.mp4", Elsewhere)],
                "\u{201c}film.mp4\u{201d} can't be opened",
                "film.mp4: can't be opened from there. Open files like this from a folder that is mounted here, or copy them here first.",
            ),
            (
                &[("", NoLink)],
                "An address can't be opened",
                "an address: this link is damaged. Copy it again from where it stands.",
            ),
            (
                &[("a", Damaged("x")), ("b", Missing), ("c", Damaged("y"))],
                "3 files can't be opened",
                "a, c: the address is damaged. Open the file from its folder. \
                 b: not found. Look in the folder whether it was moved or renamed.",
            ),
            (
                &[("a", Missing), ("b", Missing), ("c", Missing), ("d", Missing), ("e", Missing)],
                "5 files can't be opened",
                "a, b, c and 2 more: not found. Look in the folder whether it was moved or renamed.",
            ),
            (
                &[("a", Unreachable), ("b", TooMany)],
                "2 files can't be opened",
                "a: can't be reached. Look whether its drive is connected and whether you may open it. \
                 b: too many at once. Open the rest in a second step.",
            ),
            (
                &[(&long, TooMany)],
                &format!("\u{201c}{}...\u{201d} can't be opened", &long[..40]),
                &format!("{}...: too many at once. Open the rest in a second step.", &long[..40]),
            ),
        ];
        for (not, title, body) in cases {
            let one = |(name, why): &(&str, WhyNot)| NotOpened {
                name: (!name.is_empty()).then(|| (*name).to_owned()),
                why: *why,
            };
            let not: Vec<NotOpened> = not.iter().map(one).collect();
            assert_eq!(message(&not), Some((title.to_owned(), body.to_owned())));
        }
        assert_eq!(message(&[]), None);
    }
}
