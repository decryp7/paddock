//! A [`Toaster`] that shows nothing: it records the toasts, can be told to fail, and plays clicks back. Public so an
//! app's wiring tests use the same fake (rule 7: tests never post real notifications).

use super::{Click, ClickSink, NoticeId, OsToast, Permission, Target, ToastError, Toaster};
use crate::notify::os::Tag;
use std::sync::Mutex;

/// Records toasts instead of showing them.
#[derive(Default)]
pub struct FakeToaster {
    shown: Mutex<Vec<OsToast>>,
    withdrawn: Mutex<Vec<NoticeId>>,
    sink: Mutex<Option<ClickSink>>,
    failing: Mutex<Option<String>>,
    permission: Mutex<Option<Permission>>,
    after_request: Mutex<Option<Permission>>,
    settings_opened: Mutex<u32>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl FakeToaster {
    /// The toasts shown so far.
    pub fn shown(&self) -> Vec<OsToast> {
        lock(&self.shown).clone()
    }

    /// The messages whose toasts were shown and taken away.
    pub fn withdrawn(&self) -> Vec<NoticeId> {
        lock(&self.withdrawn).clone()
    }

    /// Makes the next toasts fail with `reason` (`None`: succeed again).
    pub fn fail_with(&self, reason: Option<&str>) {
        *lock(&self.failing) = reason.map(str::to_string);
    }

    /// What `permission` answers.
    pub fn set_permission(&self, permission: Permission) {
        *lock(&self.permission) = Some(permission);
    }

    /// What the permission becomes once `request_permission` is called.
    pub fn set_permission_after_request(&self, permission: Permission) {
        *lock(&self.after_request) = Some(permission);
    }

    /// How often the system's notification settings were opened.
    pub fn settings_opened(&self) -> u32 {
        *lock(&self.settings_opened)
    }

    /// Plays a click on the last toast of this message. It gives back exactly what the toast held, as the OS does. False when there was no such
    /// toast, or nobody subscribed.
    pub fn click(&self, notice: NoticeId, target: Target) -> bool {
        let shown = lock(&self.shown);
        let tag = shown.iter().rev().map(|toast| &toast.tag);
        let Some(tag) = tag.clone().find(|tag| tag.notice() == notice).cloned() else {
            return false;
        };
        drop(shown);
        let sink = lock(&self.sink).clone();
        sink.map(|s| s(Click { tag, target })).is_some()
    }
}

impl Toaster for FakeToaster {
    fn show(&self, toast: &OsToast) -> Result<(), ToastError> {
        if let Some(reason) = lock(&self.failing).clone() {
            return Err(ToastError(reason));
        }
        lock(&self.shown).push(toast.clone());
        Ok(())
    }

    fn withdraw(&self, tag: &Tag) {
        // The OS takes away the toast with exactly this tag.
        if lock(&self.shown).iter().any(|toast| toast.tag == *tag) {
            lock(&self.withdrawn).push(tag.notice());
        }
    }

    fn subscribe(&self, sink: ClickSink) {
        *lock(&self.sink) = Some(sink);
    }

    fn permission(&self) -> Permission {
        lock(&self.permission).unwrap_or(Permission::Unknown)
    }

    fn request_permission(&self) -> Permission {
        if let Some(p) = *lock(&self.after_request) {
            *lock(&self.permission) = Some(p);
        }
        self.permission()
    }

    fn open_system_settings(&self) -> Result<(), ToastError> {
        *lock(&self.settings_opened) += 1;
        Ok(())
    }
}
