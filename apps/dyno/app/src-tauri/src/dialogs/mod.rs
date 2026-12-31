//! Dyno's dialogs. Each does its own work and says in its window what went wrong, so it stays open until that went well.

mod file_hash;
mod lockers;
mod web_search;

#[cfg(test)]
mod tests;

use crate::pages::parts::{note, row, text, Tone};
use dyno_core::process::ProcessRef;
use dyno_core::weblinks::HashSource;
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{AnyElement, App, Div, Entity, IntoElement, ParentElement, SharedString, Styled, Window};
use paddock_desktop::dialogs::{self, OwnButtons};

/// Asks for a file or folder and says which programs hold it open.
pub fn find_lockers(window: &mut Window, cx: &mut App) {
    open("What is locking this file?".into(), window, cx, lockers::Lockers::new);
}

/// Offers a search of the web for `about`. Nothing is sent before the person clicks.
pub fn search_the_web(about: SharedString, window: &mut Window, cx: &mut App) {
    search_the_web_for(about.clone(), about, window, cx);
}

/// Offers a search of the web for `text`, which can be long. `about` is its short name in the title.
pub fn search_the_web_for(about: SharedString, text: SharedString, window: &mut Window, cx: &mut App) {
    let title = format!("Search the web: {about}");
    open(title.into(), window, cx, move |window, cx| {
        web_search::WebSearch::new(about, text, window, cx)
    });
}

/// Reads the file of `process` and offers the page of VirusTotal for its hash.
pub fn search_the_hash(name: SharedString, process: ProcessRef, window: &mut Window, cx: &mut App) {
    let title = "Search the file's hash on VirusTotal".into();
    let source = HashSource::Process(process);
    open(title, window, cx, move |_, cx| file_hash::FileHash::new(name, source, cx));
}

/// The same for the file at `path`.
pub fn search_the_hash_of(name: SharedString, path: String, window: &mut Window, cx: &mut App) {
    let title = "Search the file's hash on VirusTotal".into();
    open(title, window, cx, move |_, cx| {
        file_hash::FileHash::new(name, HashSource::Path(path), cx)
    });
}

/// Opens a dialog that draws its own buttons.
pub(crate) fn open<V: OwnButtons>(
    title: SharedString,
    window: &Window,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) {
    let closed = dialogs::own(window.window_handle(), title.clone(), cx, build);
    cx.spawn(async move |_| {
        if let Err(why) = closed.await {
            log::error!("the dialog {title:?} did not open: {why}");
        }
    })
    .detach();
}

pub(crate) fn close(id: &'static str, label: &'static str) -> Button {
    Button::new(id, Kind::Quiet, label).on_click(|_, window, _| window.remove_window())
}

/// The buttons at the end of a dialog.
pub(crate) fn buttons(cx: &App) -> Div {
    row(Theme::get(cx).space.s2).justify_end()
}

pub(crate) fn quiet(words: impl Into<SharedString>, cx: &App) -> Div {
    let t = Theme::get(cx);
    text(t.text.body).text_color(t.colors.text_muted).child(words.into())
}

pub(crate) fn failed(why: SharedString, cx: &App) -> AnyElement {
    note("dialog-failed", Tone::Danger, why, cx).into_any_element()
}
