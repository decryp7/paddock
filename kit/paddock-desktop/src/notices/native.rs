//! The system's own notifications, through GPUI.
//!
//! GPUI doesn't say whether the person allows them. macOS shows them only for a program in its bundle, and Windows only for one whose
//! installer gave the shortcut the same `id`.

use super::Notices;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, SystemNotification, SystemNotificationAction, SystemNotificationResponse};
use paddock_health::notify::centre::NoticeId;
use paddock_health::notify::os::{Click, ClickSink, OsToast, Target, ToastError, Toaster};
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
        cx.on_system_notification_response(move |response, cx| match (click_of(&response, cx), sink.get()) {
            (Some(click), Some(sink)) => sink(click),
            _ => super::show_program(None, cx),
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
            tag: tag(toast.notice, &toast.cause).into(),
            title: toast.title.shown().to_owned().into(),
            body: toast.body.shown().to_owned().into(),
            actions: actions.collect(),
        };
        let asked = self.ask.unbounded_send(Ask::Show(notification));
        asked.map_err(|e| ToastError(e.to_string()))
    }

    fn withdraw(&self, notice: NoticeId, cause: &str) {
        // Nobody listens only when the program ends.
        gpui::if_there(self.ask.unbounded_send(Ask::Withdraw(tag(notice, cause))));
    }

    fn subscribe(&self, sink: ClickSink) {
        if self.clicks.set(sink).is_err() {
            log::error!("clicks on the system's notifications have a listener already");
        }
    }
}

/// What the system knows a message by. The same message replaces its earlier notification.
fn tag(notice: NoticeId, cause: &str) -> String {
    format!("{}:{cause}", notice.0)
}

/// The click that the system reports, when it is about a message that is still there. A notification may be older than this run of the
/// program, and its number may belong to another message by now: its buttons must not act on that one.
fn click_of(response: &SystemNotificationResponse, cx: &App) -> Option<Click> {
    let (id, cause) = response.tag.split_once(':')?;
    let notice = NoticeId(id.parse().ok()?);
    let target = match &response.action_id {
        None => Target::Toast,
        Some(id) => Target::from_id(id)?,
    };
    let now = cx.try_global::<Notices>()?.centre.find(notice)?;
    (now.cause == cause).then_some(Click { notice, target })
}
