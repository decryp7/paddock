//! The checks of this run of the program. A check that one page began shows on the others too.

use super::model::{Chosen, Results};
use crate::data::{self, Answer, Asker, Counts, Live, Shows};
use crate::dto::{CommandError, ErrorCode};
use dyno_core::diagnosis::Diagnosis;
use dyno_core::metrics::Reading;
use dyno_core::protocol::{Reply, Request};
use gpui::{App, AppContext, Context, Entity, Global, Task};
use std::sync::Arc;
use std::time::Duration;

/// An agent that has only just begun knows nothing yet. It is asked again this soon, and so often.
pub(super) const SOON: Duration = Duration::from_secs(1);
pub(super) const TIMES: u32 = 30;
/// What it says when none of them brought anything.
pub(super) const NEVER_MEASURED: &str =
    "Dyno has not measured this computer yet, although it asked for half a minute. Try again; if that doesn't help, restart Dyno.";

/// Every check of this run, and the one that runs.
pub(crate) struct Checks {
    /// What the newest check found.
    newest: Live<Arc<Diagnosis>>,
    /// It and the ones before, each with the time of its check, whichever agent they are from.
    results: Option<Results>,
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
        newest: Live::counting(Counts::Once),
        results: None,
        chosen: Chosen::default(),
        asks: None,
        asker: Asker::new(cx, Checks::anew),
    });
    cx.set_global(Kept(made.clone()));
    made
}

/// Whether a check runs, wherever it began.
pub(crate) fn is_asking(cx: &App) -> bool {
    cx.try_global::<Kept>().is_some_and(|kept| kept.0.read(cx).is_asking())
}

/// What the agent found, or why it knows nothing yet.
pub(crate) fn known(found: Reading<Diagnosis>) -> Result<Diagnosis, CommandError> {
    match found {
        Reading::Available(d) => Ok(d),
        Reading::Unavailable(why) => Err(CommandError::new(ErrorCode::Internal, why)),
    }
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
        self.newest.asks();
        self.chosen.newest();
        self.asks = Some(cx.spawn(async move |checks, cx| {
            let mut left = TIMES;
            let answer = loop {
                let asked = checks.update(cx, |checks, cx| checks.asker.ask(Request::WhySlow, read, cx));
                // The program ends.
                let Ok(answer) = asked else { return };
                let answer = answer.await;
                left -= 1;
                let mut too_early = false;
                let answer = answer.and_then(|found| {
                    too_early = matches!(found, Reading::Unavailable(_));
                    match found {
                        Reading::Unavailable(_) => Err(CommandError::new(ErrorCode::Internal, NEVER_MEASURED)),
                        found => known(found),
                    }
                });
                // It still checks, and says so, until the first sample is there.
                if !too_early || left == 0 {
                    break answer;
                }
                cx.background_executor().timer(SOON).await;
            };
            // As above.
            gpui::if_there(checks.update(cx, |checks, cx| {
                checks.asks = None;
                checks.came(answer, cx);
            }));
        }));
        cx.notify();
    }

    pub(super) fn came(&mut self, answer: Answer<Diagnosis>, cx: &mut Context<Self>) {
        let results = &mut self.results;
        self.newest.came(answer.and_then(|d| {
            let all = Results::and(results.take(), d);
            let newest = all.newest().clone();
            *results = Some(all);
            Ok(newest)
        }));
        cx.notify();
    }

    /// There is a new connection, or news was lost. A result of the agent that answers needs no other.
    fn anew(&mut self, cx: &mut Context<Self>) {
        if self.newest.current(&data::standing(cx)).is_err() && !matches!(self.shows(cx), Shows::Unasked) {
            self.run(cx);
        }
    }

    /// Whether a check runs.
    pub fn is_asking(&self) -> bool {
        self.asks.is_some()
    }

    /// The newest result, for [`data::all`].
    pub(super) fn newest(&self) -> &Live<Arc<Diagnosis>> {
        &self.newest
    }

    pub(super) fn shows(&self, cx: &App) -> Shows<&Arc<Diagnosis>> {
        data::all(&self.newest).shows(&data::standing(cx))
    }

    /// The results so far.
    pub(super) fn known(&self) -> Option<&Results> {
        self.results.as_ref()
    }

    /// So many results are kept.
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.known().map_or(0, |all| all.all().count())
    }

    pub(super) fn chosen(&self) -> &Chosen {
        &self.chosen
    }

    /// Shows this result, or the newest.
    pub(super) fn choose(&mut self, d: Option<&Arc<Diagnosis>>, cx: &mut Context<Self>) {
        match d.zip(self.results.as_ref()) {
            Some((d, all)) => self.chosen.choose(d, all),
            None => self.chosen.newest(),
        }
        cx.notify();
    }
}
