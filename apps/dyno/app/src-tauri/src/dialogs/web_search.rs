use super::{buttons, close, failed, quiet};
use crate::data::{self, Asker};
use crate::dto::CommandError;
use crate::pages::parts::{column, said};
use crate::pages::trouble;
use dyno_core::protocol::{Reply, Request};
use dyno_core::weblinks::{SearchSeed, MAX_QUERY_CHARS};
use gpui::button::{Button, Kind};
use gpui::component::input::InputState;
use gpui::field::Field;
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString, Subscription, Task, Window};
use paddock_desktop::dialogs::{Confirm, OwnButtons};

pub(super) struct WebSearch {
    about: SharedString,
    /// What the engine cleans and the person then edits.
    text: SharedString,
    query: Entity<InputState>,
    seed: Option<SearchSeed>,
    failed: Option<CommandError>,
    asks: Option<Task<()>>,
    _typed: Subscription,
    /// A new connection prepares the text when there is none yet.
    _anew: Asker,
}

fn removed(seed: &SearchSeed) -> String {
    if seed.removed.is_empty() {
        "Nothing private was found in this text.".into()
    } else {
        format!("Removed from the text: {}.", seed.removed.join(", "))
    }
}

impl WebSearch {
    pub fn new(about: SharedString, text: SharedString, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let query = cx.new(|cx| InputState::new(window, cx));
        let handle = window.window_handle();
        let anew = move |_: &mut Self, cx: &mut Context<Self>| {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                // A dialog that was closed needs no text.
                let _ = handle.update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        if view.seed.is_none() && view.asks.is_none() {
                            view.prepare(window, cx);
                        }
                    })
                });
            });
        };
        cx.new(|cx| {
            let mut view = Self {
                _anew: Asker::new(cx, anew),
                _typed: cx.observe(&query, |_, _, cx| cx.notify()),
                about,
                text,
                query,
                seed: None,
                failed: None,
                asks: None,
            };
            view.prepare(window, cx);
            view
        })
    }

    /// Prepares the text once more.
    fn again(&mut self, window: &Window, cx: &mut Context<Self>) {
        // A new connection prepares it.
        if data::standing(cx).away().is_some() {
            return data::again(cx);
        }
        self.prepare(window, cx);
    }

    /// Has the engine take out of the text what is private.
    fn prepare(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.failed = None;
        let text = self.text.to_string();
        let read = |reply| match reply {
            Reply::SearchSeed(seed) => Some(seed),
            _ => None,
        };
        let seed = data::act(Request::SearchSeed { text }, read, cx);
        self.asks = Some(cx.spawn_in(window, async move |view, cx| {
            // at once: the person edits the text, so it is theirs from here on.
            let seed = seed.await.into_result();
            // A dialog that was closed needs no answer.
            gpui::if_there(view.update_in(cx, |view, window, cx| {
                view.asks = None;
                match seed {
                    Ok(seed) => {
                        view.query.update(cx, |query, cx| {
                            query.set_value(seed.text.clone(), window, cx);
                            query.focus(window, cx);
                        });
                        view.seed = Some(seed);
                    }
                    Err(e) => view.failed = Some(e),
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }

    fn wanted(&self, cx: &App) -> Option<String> {
        let query = self.query.read(cx).value().trim().to_owned();
        let may = self.seed.is_some() && self.asks.is_none() && !query.is_empty() && !is_long(&query);
        may.then_some(query)
    }

    fn search(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(query) = self.wanted(cx) else { return };
        self.failed = None;
        // The address went to the browser, so it isn't in the answer.
        let opened = data::act(Request::WebSearch { query }, data::done, cx);
        self.asks = Some(cx.spawn_in(window, async move |view, cx| {
            // at once: the dialog closes, or says why not.
            let opened = opened.await.into_result();
            // A dialog that was closed needs no answer.
            gpui::if_there(view.update_in(cx, |view, window, cx| {
                view.asks = None;
                match opened {
                    Ok(()) => window.remove_window(),
                    Err(e) => view.failed = Some(e),
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }
}

fn is_long(query: &str) -> bool {
    query.chars().nth(MAX_QUERY_CHARS).is_some()
}

impl OwnButtons for WebSearch {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx = &*cx;
        let t = *Theme::get(cx);
        let long = is_long(self.query.read(cx).value().trim()).then(|| format!("Use at most {MAX_QUERY_CHARS} characters."));
        let field = |seed: &SearchSeed| {
            Field::text("search-for", "Search for", &self.query, cx)
                .about(removed(seed))
                .wrong(long)
                .on(t.colors.bg)
        };
        let what = match &self.seed {
            Some(seed) => field(seed).into_any_element(),
            None if self.asks.is_some() => quiet("Preparing the search text...", cx).into_any_element(),
            None => Button::new("search-again", Kind::Ordinary, "Try again")
                .on_click(cx.listener(|view, _, window, cx| view.again(window, cx)))
                .into_any_element(),
        };
        let hint = "Edit the text if you like. Nothing leaves your computer until you click Search; then your browser opens a search for \
                    exactly this text.";
        column(t.space.s3)
            .on_action(cx.listener(|view, _: &Confirm, window, cx| view.search(window, cx)))
            .child(said(t.text.body, format!("About {}", self.about)))
            .child(quiet(hint, cx))
            .children(self.failed.as_ref().map(|e| failed(trouble::said(e).into(), cx)))
            .child(what)
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search = Button::new("search-go", Kind::Main, "Search")
            .off(self.wanted(cx).is_none())
            .on_click(cx.listener(|view, _, window, cx| view.search(window, cx)));
        buttons(cx).child(close("search-cancel", "Cancel")).child(search)
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn what_was_taken_out_is_said() {
        let of = |removed: &[&str]| {
            super::removed(&SearchSeed {
                text: String::new(),
                removed: removed.iter().map(ToString::to_string).collect(),
            })
        };
        assert_eq!(of(&[]), "Nothing private was found in this text.");
        assert_eq!(of(&["1 home folder", "2 GUIDs"]), "Removed from the text: 1 home folder, 2 GUIDs.");
    }
}
