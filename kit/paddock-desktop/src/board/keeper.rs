//! Who keeps what the person arranged.

use super::View;
use crate::layout;
use gpui::{App, Task};
use paddock_widgets::{Catalogue, Edit, Stored, WidgetError, view};
use std::cell::RefCell;
use std::rc::Rc;

/// Keeps a board's arrangement and changes it. A program that has a place for it brings its own; [`super::Board::kept`] is for all others.
/// Where the keeper is another program, a request that couldn't be sent is [`WidgetError::Invalid`] with a sentence that says why.
pub trait Keeper<C: Catalogue>: 'static {
    /// The arrangement as it is now.
    fn read(&self, cx: &mut App) -> Task<Result<View<C>, WidgetError>>;

    /// Changes the arrangement of this revision and gives the new one; [`WidgetError::Stale`] when it isn't the newest any more.
    fn edit(&self, edit: Edit<C::Widget>, revision: u64, cx: &mut App) -> Task<Result<View<C>, WidgetError>>;
}

/// In the file with the windows and panels.
pub(super) struct InLayout<C: Catalogue>(pub Rc<RefCell<Stored<C>>>);

impl<C: Catalogue> Keeper<C> for InLayout<C> {
    fn read(&self, _: &mut App) -> Task<Result<View<C>, WidgetError>> {
        Task::ready(Ok(view(&self.0.borrow())))
    }

    fn edit(&self, edit: Edit<C::Widget>, revision: u64, cx: &mut App) -> Task<Result<View<C>, WidgetError>> {
        let now = self.0.borrow_mut().edit_at(revision, edit);
        if now.is_ok() {
            layout::changed(cx);
        }
        Task::ready(now)
    }
}
