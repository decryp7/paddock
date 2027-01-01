//! The system's own notifications, through GPUI.
//!
//! GPUI doesn't say whether the person allows them. macOS shows them only for a program in its bundle, and Windows only for one whose
//! installer gave the shortcut the same `id`.

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, SystemNotification, SystemNotificationAction, SystemNotificationResponse};
use paddock_health::notify::os::{Click, ClickSink, OsToast, Tag, Target, ToastError, Toaster};
use std::sync::{Arc, OnceLock};

/// What the system is asked for, in this order.
enum Ask {
    Show(SystemNotification),
    /// Takes away the notification with this tag.
    Withdraw(String),
}

/// Shows notifications of the system. Make it once, before the first window opens.
pub struct Native {
    ask: UnboundedSender<Ask>,
    clicks: Arc<OnceLock<ClickSink>>,
}

impl Native {
    /// `id` and `name` are the program's.
    #[expect(clippy::disallowed_methods, reason = "the one place that talks to the system")]
    pub fn new(id: &str, name: &str, cx: &mut App) -> Self {
        cx.set_app_identity(id, name);
        let (ask, mut asked) = unbounded();
        cx.spawn(async move |cx| {
            while let Some(ask) = asked.next().await {
                cx.update(|cx| match ask {
                    Ask::Show(notification) => cx.show_system_notification(notification),
                    Ask::Withdraw(tag) => cx.dismiss_system_notification(&tag).detach(),
                });
            }
        })
        .detach();
        let clicks = Arc::<OnceLock<ClickSink>>::default();
        let sink = clicks.clone();
        // GPUI knows one listener. This one takes the place of GPUI Kit's, whose own notifications nobody uses.
        cx.on_system_notification_response(move |response, cx| match (click_of(&response), sink.get()) {
            (Some(click), Some(sink)) => sink(click),
            _ => super::show_program("", cx),
        });
        Self { ask, clicks }
    }
}

impl Toaster for Native {
    fn show(&self, toast: &OsToast) -> Result<(), ToastError> {
        let actions = toast.buttons.iter().map(|b| SystemNotificationAction {
            id: b.slot.id().into(),
            label: b.label.clone().into(),
        });
        let notification = SystemNotification {
            tag: toast.tag.to_string().into(),
            title: toast.title.shown().to_owned().into(),
            body: toast.body.shown().to_owned().into(),
            actions: actions.collect(),
        };
        let asked = self.ask.unbounded_send(Ask::Show(notification));
        asked.map_err(|e| ToastError(e.to_string()))
    }

    fn withdraw(&self, tag: &Tag) {
        // Nobody listens only when the program ends.
        gpui::if_there(self.ask.unbounded_send(Ask::Withdraw(tag.to_string())));
    }

    fn subscribe(&self, sink: ClickSink) {
        if self.clicks.set(sink).is_err() {
            log::error!("clicks on the system's notifications have a listener already");
        }
    }
}

/// The click that the system reports. None when the system gives back what no notification of ours has.
fn click_of(response: &SystemNotificationResponse) -> Option<Click> {
    let target = match &response.action_id {
        None => Target::Toast,
        Some(id) => Target::from_id(id)?,
    };
    Some(Click {
        tag: Tag::from_text(&response.tag)?,
        target,
    })
}
