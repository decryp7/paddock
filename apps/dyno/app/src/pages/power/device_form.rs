//! The form of a computer to wake, in a window of its own.

use super::devices_model::password;
use super::{last_sent, switch, Does, Told};
use crate::data;
use crate::pages::parts::{column, note, row, Tone};
use dyno_core::protocol::{Reply, Request};
use dyno_core::refused::Refused;
use dyno_core::wol::{validate_input, DeviceField, WolDeviceInput, WolView};
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::field::Field;
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Styled, Subscription, Window};
use paddock_desktop::dialogs::{self, Confirm, OwnButtons};

/// Opens it over `window`. `has_password`: one is saved for this computer.
pub(super) fn show(input: WolDeviceInput, has_password: bool, window: &Window, cx: &mut App) {
    let title = if input.id.is_some() {
        "Change a computer"
    } else {
        "Add a computer"
    };
    let closed = dialogs::own(window.window_handle(), title, cx, move |window, cx| {
        cx.new(|cx| Form::new(input, has_password, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(e) = closed.await {
            log::warn!("the form of a computer to wake could not be shown: {e}");
        }
    })
    .detach();
}

struct Form {
    /// What the form began with. What is typed stands in the fields.
    input: WolDeviceInput,
    has_password: bool,
    removes_password: bool,
    name: Entity<InputState>,
    mac: Entity<InputState>,
    ip: Entity<InputState>,
    password: Entity<InputState>,
    /// The saved computers, for the rule that each address is saved once.
    saved: Entity<Told<WolView>>,
    /// What is wrong, once the person wanted to save.
    wrong: Option<Refused<DeviceField>>,
    saves: Does,
    _hears: [Subscription; 4],
}

impl Form {
    fn new(input: WolDeviceInput, has_password: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut line = |text: &str, like: &'static str| {
            let text = text.to_owned();
            cx.new(|cx| InputState::new(window, cx).default_value(text).placeholder(like))
        };
        let name = line(&input.name, "");
        let mac = line(&input.mac, "00:11:22:33:44:55");
        let ip = line(input.last_ip.as_deref().unwrap_or_default(), "192.168.1.20");
        let like = if has_password { "Saved. Type to replace it" } else { "01:02:03:04" };
        let password = cx.new(|cx| InputState::new(window, cx).placeholder(like).masked(true));
        let changed = |field: &Entity<InputState>, cx: &mut Context<Self>| {
            cx.subscribe(field, |form: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    form.wrong = None;
                    cx.notify();
                }
            })
        };
        Self {
            _hears: [changed(&name, cx), changed(&mac, cx), changed(&ip, cx), changed(&password, cx)],
            input,
            has_password,
            removes_password: false,
            name,
            mac,
            ip,
            password,
            saved: Told::kept(cx),
            wrong: None,
            saves: Does::default(),
        }
    }

    fn wanted(&self, cx: &App) -> WolDeviceInput {
        let typed = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        WolDeviceInput {
            name: typed(&self.name),
            mac: typed(&self.mac),
            last_ip: Some(typed(&self.ip)).filter(|ip| !ip.is_empty()),
            secure_on: password(&self.password.read(cx).value(), self.removes_password),
            ..self.input.clone()
        }
    }

    /// The window stays open until it is saved, so that nothing typed is lost.
    fn saves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let device = self.wanted(cx);
        // The agent's own rule, so that the words stand at their field.
        // at once: the check, and the agent looks again
        let saved = last_sent(&self.saved.read(cx).live);
        if let Some(Err(wrong)) = saved.map(|saved| validate_input(&device, &saved.devices)) {
            let field = wrong.field.map(|field| match field {
                DeviceField::Name => &self.name,
                DeviceField::Mac => &self.mac,
                DeviceField::Ip => &self.ip,
                DeviceField::Password => &self.password,
            });
            if let Some(field) = field {
                field.focus_handle(cx).focus(window, cx);
            }
            self.wrong = Some(wrong);
            return cx.notify();
        }
        if self.saves.begins() {
            let begun = data::act(Request::WolSave { device }, |r| matches!(r, Reply::Wol(_)).then_some(()), cx);
            Does::closes(begun, |form: &mut Self| &mut form.saves, window, cx);
        }
    }
}

impl OwnButtons for Form {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let wrong = |field| self.wrong.as_ref().filter(|w| w.field == field).map(|w| w.why.clone());
        let at = |field| wrong(Some(field));
        let removes = self.has_password.then(|| {
            let change = cx.listener(|form: &mut Self, on: &bool, _, cx| {
                form.removes_password = *on;
                cx.notify();
            });
            let state = (self.removes_password, false);
            switch("remove-password", "Remove the saved password", "", state, change, cx)
        });
        let whole = wrong(None).or_else(|| self.saves.problem.clone());
        column(t.space.s3)
            .on_action(cx.listener(|form, _: &Confirm, window, cx| form.saves(window, cx)))
            .child(Field::text("device-name", "Name", &self.name, cx).wrong(at(DeviceField::Name)))
            .child(Field::text("device-mac", "Hardware (MAC) address", &self.mac, cx).wrong(at(DeviceField::Mac)))
            .child(
                Field::text("device-ip", "Network address", &self.ip, cx)
                    .about("It may stay empty. \"Test\" uses it, and Dyno keeps it up to date.")
                    .wrong(at(DeviceField::Ip)),
            )
            .child(
                Field::text("device-password", "SecureOn password", &self.password, cx)
                    .about("Few network cards need one, so it may stay empty. Dyno keeps it apart from its database and its log.")
                    .wrong(at(DeviceField::Password)),
            )
            .children(removes)
            .children(whole.map(|why| note("device-problem", Tone::Danger, why, cx)))
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = match (self.saves.now, self.input.id) {
            (true, _) => "Saving…",
            (false, None) => "Add computer",
            (false, Some(_)) => "Save changes",
        };
        let save = Button::new("save-device", Kind::Main, words)
            .off(self.saves.now)
            .on_click(cx.listener(|form, _, window, cx| form.saves(window, cx)));
        row(Theme::get(cx).space.s2)
            .justify_end()
            .child(Button::new("cancel", Kind::Quiet, "Cancel").on_click(|_, window, _| window.remove_window()))
            .child(save)
    }
}

#[cfg(test)]
mod tests {
    use super::super::devices_model::nobody;
    use super::*;
    use crate::app::tests::Stage;
    use gpui::TestAppContext;

    /// The kit draws dots for a masked field, and tells its text to no other program.
    #[gpui::test]
    fn only_the_password_is_drawn_as_dots(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let window = stage.main().window();
        stage.cx.update(|cx| {
            let masked = window.update(cx, |_, window, cx| {
                let form = cx.new(|cx| Form::new(nobody(), true, window, cx));
                let form = form.read(cx);
                [&form.password, &form.mac].map(|field| field.read(cx).presentation().is_masked())
            });
            assert_eq!(masked.unwrap(), [true, false]);
        });
    }
}
