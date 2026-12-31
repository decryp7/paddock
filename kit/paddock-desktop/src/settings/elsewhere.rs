//! Settings that the program keeps somewhere else than in its own file, such as with its service. The window shows them like its own.

use super::{Started, store};
use crate::state::Reading;
use futures::FutureExt;
use gpui::{App, BorrowAppContext, Global, Task};
use serde_json::Value;
use std::rc::Rc;
use store::{FieldError, SectionView, SetResult, SettingsError, validate_field};

/// These settings as they are now.
#[derive(Debug, Clone, Default)]
pub struct Elsewhere {
    /// Every section, always. While the values aren't known, those in here are seen nowhere.
    pub sections: Vec<SectionView>,
    /// How well the values are known. An old value shows, and can't be changed.
    pub known: Reading<()>,
}

/// Why nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The value doesn't fit. The same one again is refused again.
    Value(String),
    /// It did not work now. The person can try the same once more.
    Now(String),
    /// The person was asked first, and keeps the value that is there.
    Kept,
}

type Changed = Result<(), Refused>;

type Change = dyn Fn(&str, Value, &mut App) -> Task<Changed>;

pub(super) struct Others {
    shown: Elsewhere,
    change: Rc<Change>,
    again: Rc<dyn Fn(&mut App)>,
}

impl Global for Others {}

/// Shows these settings too, below the program's own. `change` gets a section and an object with the new values, which are all allowed. It
/// tells the values that hold now by [`tell`] before it is done, also when it was refused because somebody else changed them; with a reason
/// nothing was changed. `again` reads the settings again.
pub fn add_elsewhere(
    shown: Elsewhere,
    change: impl Fn(&str, Value, &mut App) -> Task<Changed> + 'static,
    again: impl Fn(&mut App) + 'static,
    cx: &mut App,
) {
    cx.set_global(Others {
        shown,
        change: Rc::new(change),
        again: Rc::new(again),
    });
}

/// The settings of [`add_elsewhere`] changed, or how well they are known.
pub fn tell(shown: Elsewhere, cx: &mut App) {
    if cx.has_global::<Others>() {
        cx.update_global(|others: &mut Others, _| others.shown = shown);
    }
}

pub(super) fn all(cx: &App) -> Vec<SectionView> {
    cx.try_global::<Others>().map(|o| o.shown.sections.clone()).unwrap_or_default()
}

/// How well the values of this section are known. `None`: it is one of the program's own.
pub(super) fn known<'a>(section: &str, cx: &'a App) -> Option<&'a Reading<()>> {
    let shown = &cx.try_global::<Others>()?.shown;
    shown.sections.iter().any(|s| s.section.id == section).then_some(&shown.known)
}

pub(super) fn again(cx: &mut App) {
    if let Some(again) = cx.try_global::<Others>().map(|o| o.again.clone()) {
        again(cx);
    }
}

/// Changes values of a section that isn't the program's own. `None`: there is no such one.
pub(super) fn change(section: &str, values: &Value, cx: &mut App) -> Option<Task<Result<SetResult, SettingsError>>> {
    let others = cx.try_global::<Others>()?;
    let found = others.shown.sections.iter().find(|s| s.section.id == section)?;
    let mut wanted = serde_json::Map::new();
    let mut errors = Vec::new();
    for (key, value) in values.as_object().into_iter().flatten() {
        let Some(field) = found.section.find(key) else {
            let (section, key) = (section.to_owned(), key.clone());
            return Some(Task::ready(Err(SettingsError::UnknownField { section, key })));
        };
        let value = if value.is_null() { &field.default } else { value };
        match validate_field(field, value) {
            Ok(value) => drop(wanted.insert(key.clone(), value)),
            Err(why) => errors.push(FieldError::new(key, why)),
        }
    }
    let result = SetResult {
        applied: errors.is_empty(),
        restart_required: false,
        errors,
        values: found.values.clone(),
    };
    if !result.applied {
        return Some(Task::ready(Ok(result)));
    }
    let (change, id) = (others.change.clone(), section.to_owned());
    let before = cx.global::<Started>().last.borrow().clone();
    let changed = cx
        .spawn(async move |cx| {
            before.await;
            let changing = cx.update(|cx| change(&id, Value::Object(wanted), cx));
            match changing.await {
                Ok(()) => Ok(result),
                Err(Refused::Value(why)) => Ok(SetResult {
                    applied: false,
                    errors: vec![FieldError::new("", why)],
                    ..result
                }),
                Err(Refused::Kept) => Ok(SetResult { applied: false, ..result }),
                Err(Refused::Now(message)) => Err(SettingsError::Apply { section: id, message }),
            }
        })
        .shared();
    let last = changed.clone();
    let last = cx.spawn(async move |_| drop(last.await)).shared();
    *cx.global::<Started>().last.borrow_mut() = last;
    Some(cx.spawn(async move |_| changed.await))
}
