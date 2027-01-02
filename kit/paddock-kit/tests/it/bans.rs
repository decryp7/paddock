//! One function for each path that the kit adds to clippy.toml. Nobody calls them; Clippy reads them. When an entry is missing or misspelt,
//! its `expect` has nothing to expect, and that is an error in the checks.
#![allow(dead_code, reason = "only Clippy reads these")]

use gpui::{App, AppContext, AsyncApp, Context, Empty, IntoElement, Render, Window, WindowOptions};

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn app_open_window(cx: &mut App) {
    drop(cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Nothing)));
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn async_app_open_window(cx: &AsyncApp) {
    drop(cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Nothing)));
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn kit_open_window(cx: &mut App) {
    drop(gpui::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Nothing)));
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn activate(cx: &App) {
    cx.activate(true);
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn show_system_notification(cx: &App, notification: gpui::SystemNotification) {
    cx.show_system_notification(notification);
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn open_url(cx: &App) {
    cx.open_url("https://example.org");
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn opened_url(cx: &gpui::TestAppContext) {
    drop(cx.opened_url());
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn application() {
    drop(gpui::application());
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn headless() {
    drop(gpui::platform::headless());
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn current_platform() {
    drop(gpui::platform::current_platform(true));
}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_button(_: gpui::component::button::Button) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_notification(_: gpui::component::notification::Notification) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_menu(_: gpui::component::menu::PopupMenu) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_select(_: gpui::component::select::SelectState<Vec<gpui::SharedString>>) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_tooltip(_: gpui::component::tooltip::Tooltip) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_switch(_: gpui::component::switch::Switch) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_checkbox(_: gpui::component::checkbox::Checkbox) {}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn plain_click() -> impl IntoElement {
    gpui::StatefulInteractiveElement::on_click(gpui::InteractiveElement::id(gpui::div(), "plain"), |_, _, _| {})
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn plain_button_click() -> impl IntoElement {
    gpui::base::Button::new("plain").on_click(|_, _, _| {})
}
