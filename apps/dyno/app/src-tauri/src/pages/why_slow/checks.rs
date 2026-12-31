//! The checks of this run of the program. A check that one page began shows on the others too.

use super::model::{Chosen, Results};
use crate::data::{self, Asker, Live, Shows};
use dyno_core::diagnosis::Diagnosis;
use dyno_core::protocol::{Reply, Request};
use gpui::{App, AppContext, Context, Entity, Global, Task};
use std::sync::Arc;

/// Every check of this run, and the one that runs.
pub(crate) struct Checks {
    results: Live<Results>,
    chosen: Chosen,
    asks: Option<Task<()>>,
    asker: Asker,
}

pub(super) struct Kept(pub Entity<Checks>);

impl Global for Kept {}

/// The one store of the checks, for as long as the program runs.
pub(crate) fn checks(cx: &mut App) -> Entity<Checks> {
    if let Some(kept) = cx.try_global::<Kept>() {
        return kept.0.clone();
    }
    let made = cx.new(|cx| Checks {
        results: Live::default(),
        chosen: Chosen::default(),
        asks: None,
        asker: Asker::new(cx, Checks::anew),
    });
    cx.set_global(Kept(made.clone()));
    made
}

impl Checks {
    /// Begins a check, unless one runs.
    pub fn run(&mut self, cx: &mut Context<Self>) {
        if self.is_asking() {
            return;
        }
        let read = |reply| match reply {
            Reply::Diagnosis(d) => Some(d),
            _ => None,
        };
        self.results.asks();
        let answer = self.asker.ask(Request::WhySlow, read, cx);
        self.asks = Some(cx.spawn(async move |checks, cx| {
            let answer = answer.await;
            // The program ends.
            gpui::if_there(checks.update(cx, |checks, cx| {
                checks.asks = None;
                // Each result says when it was checked, so the earlier ones stay, whichever agent they are from.
                let earlier = checks.known(cx).cloned();
                if answer.problem().is_none() {
                    checks.chosen.newest();
                }
                checks.results.came(answer.and_then(|d| Ok(Results::and(earlier, d))));
                cx.notify();
            }));
        }));
        cx.notify();
    }

    /// There is a new connection, or news was lost. A result that is still the one of now needs no other.
    fn anew(&mut self, cx: &mut Context<Self>) {
        if matches!(self.shows(cx), Shows::Old(..) | Shows::Unknown(_)) {
            self.run(cx);
        }
    }

    /// Whether a check runs.
    pub fn is_asking(&self) -> bool {
        self.asks.is_some()
    }

    /// The newest result, whatever the page "Why slow" shows.
    pub fn newest(&self, cx: &App) -> Shows<&Arc<Diagnosis>> {
        self.shows(cx).map(Results::newest)
    }

    pub(super) fn results(&self) -> &Live<Results> {
        &self.results
    }

    pub(super) fn shows(&self, cx: &App) -> Shows<&Results> {
        self.results.shows(&data::standing(cx))
    }

    /// The results so far, however old.
    pub(super) fn known(&self, cx: &App) -> Option<&Results> {
        match self.shows(cx) {
            Shows::Now(all) | Shows::Renews(all, _) | Shows::Old(all, ..) => Some(all),
            Shows::Unasked | Shows::Waiting | Shows::Unknown(_) => None,
        }
    }

    pub(super) fn chosen(&self) -> &Chosen {
        &self.chosen
    }

    /// Shows this result, or the newest.
    pub(super) fn choose(&mut self, d: Option<&Arc<Diagnosis>>, cx: &mut Context<Self>) {
        let all = self.known(cx).cloned();
        match d.zip(all) {
            Some((d, all)) => self.chosen.choose(d, &all),
            None => self.chosen.newest(),
        }
        cx.notify();
    }
}
