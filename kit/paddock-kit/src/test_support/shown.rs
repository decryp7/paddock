//! Which page of a program a window shows. The program says it itself, by the name from its one list of pages, each time it draws.

use crate::{AnyWindowHandle, App, Global, SharedString, WindowId};
use std::collections::HashMap;

#[derive(Default)]
struct Shown(HashMap<WindowId, SharedString>);

impl Global for Shown {}

/// This window shows this page now. The window's frame calls it. `None`: the window has no list of pages.
pub fn says(window: AnyWindowHandle, page: Option<SharedString>, cx: &mut App) {
    let id = window.window_id();
    let all = &mut cx.default_global::<Shown>().0;
    match page {
        Some(page) => drop(all.insert(id, page)),
        None => drop(all.remove(&id)),
    }
}

/// The page that this window showed when it was drawn last. `None`: it has no list of pages.
pub fn of(window: AnyWindowHandle, cx: &App) -> Option<SharedString> {
    cx.try_global::<Shown>()?.0.get(&window.window_id()).cloned()
}
