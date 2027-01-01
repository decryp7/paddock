//! Before panels close: one question for everything in them that would be lost. Whoever closes a panel comes through here, by
//! [`Dock::close`] (menu, keys, middle click, and the X of a panel's own window) or by [`Dock::reset`], and so do the X of the main window
//! and the end of the program ([`windows::before_close`]).
//!
//! [`Dock::close`]: super::Dock::close
//! [`Dock::reset`]: super::Dock::reset
//! [`windows::before_close`]: crate::windows::before_close

use super::drafts::{Fate, Typed, Way, fate, size};
use super::panel::DockPanel;
use crate::dialogs::{self, Choice, Question};
use gpui::text::t;
use gpui::{AnyWindowHandle, App, Entity, SharedString, Task};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

const SAVE: &str = "save-panels";
const DISCARD: &str = "discard-panels";
/// So many names stand in the question. The others are counted.
const NAMED: usize = 5;

/// What the person wants to discard, as it was when they were asked. It is only noted here: the step that really closes the panels carries
/// it out ([`carry_out`](Self::carry_out)). Whoever closes them holds this on the way there, so when the closing is called off it is gone,
/// and the text is still in its panel.
#[derive(Clone, Default)]
pub(crate) struct Agreed(Rc<RefCell<Vec<(Entity<DockPanel>, Value)>>>);

impl Agreed {
    /// Whether the person was asked about just this. What they typed since is something else.
    fn covers(&self, panel: &Entity<DockPanel>, state: &Value) -> bool {
        self.0.borrow().iter().any(|(p, s)| p == panel && s == state)
    }

    /// Call it in the step in which the panels go, or in which the program ends and nothing can call that off. Says whether there was
    /// anything.
    pub(crate) fn carry_out(&self, cx: &mut App) -> bool {
        let mut any = false;
        for (panel, state) in self.0.take() {
            let body = panel.read(cx).body();
            if body.save(cx) != state {
                continue;
            }
            body.discard(cx);
            any = true;
            if body.typed(cx) != Typed::Nothing {
                let kind = panel.read(cx).kind.id;
                log::error!("a panel of the kind {kind} still has what it was to discard, so that is kept");
            }
        }
        any
    }
}

/// One question about what would be lost when these panels go this way ([`fate`]). `None`: nothing would, and they may go in this very
/// step. Else the answer holds for what was there when it was asked, and for that alone: **whoever closes them looks again after it**, with
/// the same `agreed`, for the person can go on typing in another window, and while it is being saved.
///
/// `room`: so many bytes of what is kept there is a place for. The question stands over the window `over`. With "no", when nobody could be
/// asked, and when one of them couldn't be saved, all stay.
pub(super) fn may_close(
    panels: &[Entity<DockPanel>],
    way: Way,
    mut room: usize,
    over: AnyWindowHandle,
    agreed: &Agreed,
    cx: &mut App,
) -> Option<Task<bool>> {
    let (mut unsaved, mut homeless) = (Vec::new(), Vec::new());
    for panel in panels {
        let body = panel.read(cx).body();
        let typed = body.typed(cx);
        if fate(way, typed) == Fate::Go {
            continue;
        }
        let state = body.save(cx);
        if agreed.covers(panel, &state) {
            continue;
        }
        let takes = size(&state);
        let fits = fate(way, typed) != Fate::Keep || takes <= room;
        match fate(if fits { way } else { Way::Nowhere }, typed) {
            Fate::Go => {}
            Fate::Keep => room -= takes,
            Fate::Ask if typed == Typed::Unsaved => unsaved.push((panel.clone(), state)),
            Fate::Ask => homeless.push((panel.clone(), state)),
        }
    }
    // What can be saved comes first. The next look asks about the others.
    let can_save = !unsaved.is_empty();
    let asks = if can_save { unsaved } else { homeless };
    if asks.is_empty() {
        return None;
    }
    let names: Vec<_> = asks.iter().map(|(p, _)| p.read(cx).name(cx)).collect();
    let (title, message) = if can_save {
        (t("dock-unsaved-title"), t("dock-unsaved"))
    } else {
        (t("dock-nowhere-title"), t("dock-nowhere"))
    };
    let save = can_save.then(|| Choice::new(SAVE, t("dock-unsaved-save")));
    let discard = Choice::new(DISCARD, t("dock-unsaved-discard")).destroys();
    let question = Question {
        title,
        message: message.replace("{names}", &list(&names)).into(),
        choices: save.into_iter().chain([discard]).collect(),
    };
    let asked = dialogs::ask(over, question, cx);
    let agreed = agreed.clone();
    Some(cx.spawn(async move |cx| {
        let answer = asked.await.unwrap_or_else(|e| {
            log::warn!("panels with something unsaved stay open, because nobody could be asked: {e}");
            None
        });
        match answer {
            Some(SAVE) => {}
            Some(DISCARD) => {
                agreed.0.borrow_mut().extend(asks);
                return true;
            }
            _ => return false,
        }
        for (panel, _) in asks {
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
