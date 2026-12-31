//! What `clippy.toml` refuses of GPUI and GPUI Kit. An entry whose path no longer leads anywhere is silent; here its `expect` is not
//! fulfilled then, and Clippy says so.
#![allow(dead_code, reason = "only Clippy reads these")]

use gpui::{IntoElement, Window};

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_switch(_: gpui::component::switch::Switch) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_checkbox(_: gpui::component::checkbox::Checkbox) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_button(_: gpui::component::button::Button) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_menu(_: gpui::component::menu::PopupMenu) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_tooltip(_: gpui::component::tooltip::Tooltip) {}

#[expect(clippy::disallowed_types, reason = "shows that the ban holds")]
fn kit_notification(_: gpui::component::notification::Notification) {}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn plain_click(_: &Window) -> impl IntoElement {
    gpui::StatefulInteractiveElement::on_click(gpui::InteractiveElement::id(gpui::div(), "plain"), |_, _, _| {})
}

#[expect(clippy::disallowed_methods, reason = "shows that the ban holds")]
fn plain_button_click(_: &Window) -> impl IntoElement {
    gpui::base::Button::new("plain").on_click(|_, _, _| {})
}
