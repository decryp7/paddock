//! Windows opened, shown and closed in memory.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

mod about;
mod app;
mod beside;
mod board;
mod browser;
mod dialogs;
mod dock;
mod ending;
mod frame;
mod health;
mod jobs;
mod keeping;
mod last_window;
mod layout;
mod logging;
mod login;
mod menus;
mod notices;
mod palette;
mod past;
mod report;
mod save;
mod screens;
mod settings;
mod settings_elsewhere;
mod sidebar;
mod stage;
mod state;
mod tray;
mod updates;
mod windows;

use gpui::test_support::Page;
use gpui::{TestAppContext, VisualTestContext};

/// What a screen reader finds in this window: the role of the part with a label.
fn roles(page: &Page, cx: &TestAppContext) -> impl Fn(&str) -> Option<String> + use<> {
    let mut seen = VisualTestContext::from_window(page.window(), cx);
    seen.simulate_accessibility_activation();
    page.shows("");
    let tree = seen.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    move |label| role(&tree, label)
}

/// The role of the part with this label, anywhere below `node`.
fn role(node: &serde_json::Value, label: &str) -> Option<String> {
    match node {
        serde_json::Value::Object(fields) if fields.get("label").is_some_and(|l| l == label) => {
            Some(fields.get("role")?.as_str()?.to_owned())
        }
        serde_json::Value::Object(fields) => fields.values().find_map(|v| role(v, label)),
        serde_json::Value::Array(all) => all.iter().find_map(|v| role(v, label)),
        _ => None,
    }
}
