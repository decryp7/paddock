//! A job of the agent that a part of the settings begins, and how it ended.

use crate::app;
use crate::data::job::{self, Told};
use crate::data::{Asked, Question};
use crate::pages::parts::{column, note, said, Tone};
use crate::pages::trouble::said as why;
use dyno_core::jobs::JobSpec;
use gpui::theme::Theme;
use gpui::{App, AppContext, Context, Div, Entity, EventEmitter, Global, ParentElement, SharedString, Styled, Task};
use paddock_desktop::jobs::One;
use std::time::Duration;

/// One of this program, made when somebody first looks. It outlives the window: closing the settings doesn't stop its job.
pub(super) fn kept<T: 'static>(new: fn(&mut Context<T>) -> T, cx: &mut App) -> Entity<T> {
    struct Kept<T>(Entity<T>);
    impl<T: 'static> Global for Kept<T> {}
    if let Some(kept) = cx.try_global::<Kept<T>>() {
        return kept.0.clone();
    }
    let new = cx.new(new);
    cx.set_global(Kept(new.clone()));
    new
}

/// Asks again and again, as long as the page has this.
pub(super) fn looks_each<Q: Question, V: 'static>(each: Duration, asked: &Entity<Asked<Q>>, cx: &Context<V>) -> Task<()> {
    let asked = asked.downgrade();
    cx.spawn(async move |_, cx| loop {
        cx.background_executor().timer(each).await;
        if asked.update(cx, Asked::again_quietly).is_err() {
            return;
        }
    })
}

/// The job is over.
pub(super) struct Over {
    /// It did all that was asked. Else it failed or somebody stopped it.
    pub(super) done: bool,
}

/// At most one job, with the sentence that says what it does.
#[derive(Default)]
pub(super) struct Doing {
    does: Option<(JobSpec, &'static str)>,
    waits: Option<Task<()>>,
    shown: Option<Entity<One>>,
    /// How the last one ended, when that needs words.
    ended: Option<(Tone, SharedString)>,
}

impl EventEmitter<Over> for Doing {}

impl Doing {
    /// Whether a job is at work or about to begin.
    pub(super) fn is_at_work(&self) -> bool {
        self.waits.is_some()
    }

    /// What it does just now.
    pub(super) fn at_work(&self) -> Option<&JobSpec> {
        self.does.as_ref().map(|(spec, _)| spec)
    }

    /// Has the agent do it. `says` stands above its progress. While another one is at work nothing begins.
    pub(super) fn begins(&mut self, spec: JobSpec, says: &'static str, cx: &mut Context<Self>) {
        if self.is_at_work() {
            return;
        }
        (self.does, self.ended) = (Some((spec.clone(), says)), None);
        let begun = job::run(spec, |_| Some(()), Told::HowItEnded, cx);
        self.waits = Some(cx.spawn(async move |this, cx| {
            let ended = match begun.await {
                Ok(begun) => {
                    // conformance: dropped-error — the program ends
                    let _ = this.update(cx, |this, cx| {
                        let jobs = app::jobs(cx);
                        this.shown = Some(cx.new(|cx| One::new(&jobs, begun.id, cx)));
                        cx.notify();
                    });
                    match begun.ends.await {
                        None => Some((Tone::Info, "Stopped before it finished.".into())),
                        Some(answer) => answer.problem().map(|e| (Tone::Danger, why(e).into())),
                    }
                }
                Err(e) => Some((Tone::Danger, why(&e).into())),
            };
            // conformance: dropped-error — the program ends
            let _ = this.update(cx, |this, cx| {
                let done = ended.is_none();
                *this = Self { ended, ..Self::default() };
                cx.emit(Over { done });
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// What is seen of it: what it does, how far it is and "Cancel", or how the last one ended. `cancel` says what "Cancel" can't do.
    pub(super) fn draw(&self, id: &'static str, cancel: Option<&'static str>, cx: &App) -> Option<Div> {
        let t = Theme::get(cx);
        if self.is_at_work() {
            let quiet = cancel.map(|words| said(t.text.label, words).text_color(t.colors.text_muted));
            let begins = self.shown.is_none().then(|| said(t.text.body, "Starting…"));
            let says = self.does.as_ref().map(|(_, words)| said(t.text.body, *words));
            return Some(
                column(t.space.s2)
                    .children(says)
                    .children(self.shown.clone())
                    .children(begins)
                    .children(quiet),
            );
        }
        let (tone, words) = self.ended.clone()?;
        Some(column(t.space.s2).child(note(id, tone, words, cx)))
    }
}
