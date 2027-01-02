//! The changes of a value that the person made and that the page doesn't show yet. What they click next belongs to the new value, so the
//! control that changes is off until then, and no other one.

use super::Outcome;
use futures::channel::oneshot;
use gpui::settling::Settling;
use gpui::{App, Context, Entity, SharedString, Task};

/// Which controls wait for a change, each under the name of what it changes.
#[derive(Debug, Default)]
pub(crate) struct Changing {
    on_their_way: Vec<Change>,
    made: u64,
}

#[derive(Debug)]
struct Change {
    number: u64,
    of: Vec<SharedString>,
    stands: Settling,
}

impl Changing {
    /// Whether the page shows the newest value of this that is known, and no change of it is on its way.
    pub fn is_at_rest(&self, name: &str) -> bool {
        !self.on_their_way.iter().any(|change| change.of.iter().any(|of| of == name))
    }

    pub(super) fn is_sent(&mut self, of: Vec<SharedString>) -> u64 {
        self.made += 1;
        self.on_their_way.push(Change {
            number: self.made,
            of,
            stands: Settling::Sent,
        });
        self.made
    }

    /// The change was answered. `is_read`: the value is being read again.
    pub(super) fn is_answered(&mut self, number: u64, is_read: bool) {
        for change in self.on_their_way.iter_mut().filter(|change| change.number == number) {
            if is_read {
                change.stands.answered();
            } else {
                change.stands.is_lost();
            }
        }
        self.clears();
    }

    /// A reading ended, with a value or without one.
    pub fn was_read(&mut self) {
        for change in &mut self.on_their_way {
            change.stands.was_read();
        }
        self.clears();
    }

    fn clears(&mut self) {
        self.on_their_way.retain(|change| !change.stands.is_at_rest());
    }
}

/// A value that the person changes, kept for as long as the program runs: it hears the end of a change also when the page is gone.
pub(crate) trait Changes: Sized + 'static {
    fn changing(&mut self) -> &mut Changing;
    /// Reads it again after a change. What is on its way may be from before that and doesn't count. Each such reading ends with
    /// [`Changing::was_read`]. `false`: there is nothing to read.
    fn after_change(&mut self, cx: &mut Context<Self>) -> bool;
}

/// Sends what the person did at a control. `None`: an earlier change of the same is still on its way, and nothing was sent.
pub(crate) fn turns<V: Changes, T: 'static>(
    of: &Entity<V>,
    name: impl Into<SharedString>,
    work: impl FnOnce(&App) -> Task<Outcome<T>>,
    cx: &mut App,
) -> Option<Task<Outcome<T>>> {
    let name = name.into();
    if !of.update(cx, |of, _| of.changing().is_at_rest(&name)) {
        return None;
    }
    let work = work(cx);
    Some(sends(of, vec![name], work, cx))
}

/// The same for what the person has confirmed in a window of its own: it is sent also when a control changes the same at that moment. The
/// controls of these names are off until it was answered and the value was read again, whatever came of both. Whoever drops the task only
/// doesn't hear of it.
pub(crate) fn sends<V: Changes, T: 'static>(
    of: &Entity<V>,
    names: Vec<SharedString>,
    work: Task<Outcome<T>>,
    cx: &mut App,
) -> Task<Outcome<T>> {
    let number = of.update(cx, |of, cx| {
        cx.notify();
        of.changing().is_sent(names)
    });
    #[cfg(test)]
    let on_its_way = crate::pages::told::on_its_way(cx);
    let (tell, told) = oneshot::channel();
    let of = of.clone();
    cx.spawn(async move |cx| {
        let outcome = work.await;
        of.update(cx, |of, cx| {
            let is_read = of.after_change(cx);
            of.changing().is_answered(number, is_read);
            cx.notify();
        });
        if tell.send(outcome).is_err() {
            log::debug!("the page that made this change is closed");
        }
        #[cfg(test)]
        drop(on_its_way);
    })
    .detach();
    cx.foreground_executor().spawn(async move {
        match told.await {
            Ok(outcome) => outcome,
            // The program ends.
            Err(oneshot::Canceled) => futures::future::pending().await,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Answer;
    use gpui::{AppContext, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Value(Changing);

    impl Changes for Value {
        fn changing(&mut self) -> &mut Changing {
            &mut self.0
        }
        fn after_change(&mut self, _: &mut Context<Self>) -> bool {
            true
        }
    }

    /// The button is off then, so no click shows this one.
    #[gpui::test]
    fn the_same_is_not_sent_again_while_it_is_on_its_way(cx: &mut TestAppContext) {
        let of = cx.update(|cx| cx.new(|_| Value(Changing::default())));
        let sent = Rc::new(Cell::new(0));
        let sends = |name: &'static str, cx: &mut TestAppContext| {
            let work = |_: &App| -> Task<Outcome<()>> {
                sent.set(sent.get() + 1);
                Task::ready(Outcome(Answer::new(Ok(()), None)))
            };
            cx.update(|cx| turns(&of, name, work, cx).is_some())
        };
        assert!(sends("a", cx) && !sends("a", cx) && sends("b", cx));
        assert_eq!(sent.get(), 2, "the second one of the same was not even begun");
        cx.run_until_parked();
        assert!(!sends("a", cx), "it was answered, and the value is being read");
        cx.update(|cx| of.update(cx, |of, _| of.changing().was_read()));
        assert!(sends("a", cx));
    }

    #[test]
    fn only_what_changes_waits_and_each_end_leads_back() {
        let mut changing = Changing::default();
        let first = changing.is_sent(vec!["a".into(), "b".into()]);
        assert!(!changing.is_at_rest("a") && !changing.is_at_rest("b") && changing.is_at_rest("c"));
        changing.was_read();
        assert!(!changing.is_at_rest("a"), "a reading from before the answer counts for nothing");
        // A window changes the same meanwhile.
        let second = changing.is_sent(vec!["a".into()]);
        changing.is_answered(first, true);
        assert!(!changing.is_at_rest("b"), "the value is being read");
        changing.was_read();
        assert!(changing.is_at_rest("b"));
        assert!(!changing.is_at_rest("a"), "the second change is still on its way");
        changing.is_answered(second, false);
        assert!(changing.is_at_rest("a"), "there is nothing to read");
    }
}
