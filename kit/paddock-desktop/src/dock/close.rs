//! Before panels close: one question for everything in them that isn't saved. Whoever closes a panel comes through here, by [`Dock::close`]
//! (menu, keys, middle click, and the X of a panel's own window) or by [`Dock::reset`], and so do the X of the main window and the end of the
//! program ([`windows::before_close`]).
//!
//! [`Dock::close`]: super::Dock::close
//! [`Dock::reset`]: super::Dock::reset
//! [`windows::before_close`]: crate::windows::before_close

use super::panel::{Body, DockPanel};
use crate::dialogs::{self, Choice, Question};
use gpui::text::t;
use gpui::{AnyWindowHandle, App, Entity, SharedString, Task};

const SAVE: &str = "save-panels";
const DISCARD: &str = "discard-panels";
/// So many names stand in the question. The others are counted.
const NAMED: usize = 5;

/// One question about everything in these panels that isn't saved. `None`: nothing is, and they may close in this very step. Else the answer
/// holds for what was unsaved when it was asked, and for that alone: **whoever closes them looks again after it**, for the person can go on
/// typing in another window, and while it is being saved.
///
/// It stands over the window `over`. With "no", when nobody could be asked, and when one of them couldn't be saved, all stay.
pub(super) fn may_close(panels: &[Entity<DockPanel>], over: AnyWindowHandle, cx: &mut App) -> Option<Task<bool>> {
    let unsaved: Vec<_> = panels.iter().filter(|p| p.read(cx).is_unsaved(cx)).cloned().collect();
    if unsaved.is_empty() {
        return None;
    }
    let names: Vec<_> = unsaved.iter().map(|p| p.read(cx).name(cx)).collect();
    let question = Question {
        title: t("dock-unsaved-title"),
        message: t("dock-unsaved").replace("{names}", &list(&names)).into(),
        choices: vec![
            Choice::new(SAVE, t("dock-unsaved-save")),
            Choice::new(DISCARD, t("dock-unsaved-discard")).destroys(),
        ],
    };
    let asked = dialogs::ask(over, question, cx);
    Some(cx.spawn(async move |cx| {
        let answer = asked.await.unwrap_or_else(|e| {
            log::warn!("panels with something unsaved stay open, because nobody could be asked: {e}");
            None
        });
        match answer {
            Some(SAVE) => {}
            Some(DISCARD) => return cx.update(|cx| unsaved.iter().all(|panel| gives_up(panel, cx))),
            _ => return false,
        }
        for panel in unsaved {
            let written = cx.update(|cx| {
                let body = panel.read(cx).body();
                body.write(cx)
            });
            if !written.await {
                cx.update(|cx| super::bring(&panel, cx));
                return false;
            }
        }
        true
    }))
}

/// False: it still has something unsaved. That is a fault of the panel, and it stays: a question without an end would be worse.
fn gives_up(panel: &Entity<DockPanel>, cx: &mut App) -> bool {
    let body = panel.read(cx).body();
    body.discard(cx);
    let has_left = panel.read(cx).is_unsaved(cx);
    if has_left {
        log::error!(
            "a panel of the kind {} has something unsaved after it gave that up, and stays open",
            panel.read(cx).kind.id
        );
    }
    !has_left
}

fn list(names: &[SharedString]) -> String {
    let first = names.iter().take(NAMED).map(SharedString::as_ref).collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => first,
        more => t("dock-unsaved-more")
            .replace("{names}", &first)
            .replace("{count}", &more.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_is_counted() {
        let names: Vec<SharedString> = ["a", "b", "c", "d", "e", "f", "g"].map(Into::into).to_vec();
        for (many, said) in [(1, "a"), (5, "a, b, c, d, e"), (7, "a, b, c, d, e and 2 more")] {
            assert_eq!(list(&names[..many]), said);
        }
    }
}
