//! What a tab reads. It outlives the page: whoever comes back sees what is there, and a read goes on meanwhile.

use crate::app;
use crate::data::{job, Answer, Asker, Live};
use crate::dto::CommandError;
use crate::pages::parts::last;
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::protocol::{Reply, Request};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{AnyElement, App, AppContext, Context, Entity, Global, IntoElement, ParentElement, Styled, Task};
use paddock_desktop::jobs::{JobId, One};

/// The one `T` of this program, made when somebody first wants it.
pub(super) fn kept<T: Default + 'static>(cx: &mut App) -> Entity<T> {
    struct Kept<T>(Entity<T>);
    impl<T: 'static> Global for Kept<T> {}
    if let Some(kept) = cx.try_global::<Kept<T>>() {
        return kept.0.clone();
    }
    let new = cx.new(|_| T::default());
    cx.set_global(Kept(new.clone()));
    new
}

/// How something is read.
pub(super) enum How<T> {
    /// The agent answers at once.
    Question(Request, fn(Reply) -> Option<T>),
    /// It takes a while: the job shows how far it is and can be cancelled.
    Job(JobSpec, fn(JobOutput) -> Option<T>),
}

impl<T> Clone for How<T> {
    fn clone(&self) -> Self {
        match self {
            How::Question(request, read) => How::Question(request.clone(), *read),
            How::Job(spec, read) => How::Job(spec.clone(), *read),
        }
    }
}

/// Something read, and the job that reads it.
pub(super) struct Read<T> {
    value: Live<T>,
    asker: Option<Asker>,
    how: Option<How<T>>,
    job: Option<(JobId, Entity<One>)>,
    /// The person wants something else than the running job looks for. It begins when that one has ended, because the agent does one job of
    /// a kind at a time.
    another: bool,
    waits: Option<Task<()>>,
}

impl<T> Default for Read<T> {
    fn default() -> Self {
        Self {
            value: Live::default(),
            asker: None,
            how: None,
            job: None,
            another: false,
            waits: None,
        }
    }
}

impl<T: Send + 'static> Read<T> {
    /// Reads it when nobody has yet.
    pub fn first(&mut self, how: How<T>, cx: &mut Context<Self>) {
        if self.how.is_none() {
            self.read(how, cx);
        }
    }

    /// Reads it in this way from now on. An answer to an earlier question is not waited for, and an earlier job is cancelled.
    pub fn read(&mut self, how: How<T>, cx: &mut Context<Self>) {
        let was_job = matches!(self.how, Some(How::Job(..)));
        self.how = Some(how);
        self.value.asks();
        if was_job && self.waits.is_some() {
            self.another = true;
            self.cancels(cx);
        } else {
            self.begins(cx);
        }
        cx.notify();
    }

    /// Reads it in the same way once more.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        // What runs already brings it.
        if let Some(how) = self.how.clone().filter(|_| self.waits.is_none()) {
            self.read(how, cx);
        }
    }

    fn begins(&mut self, cx: &mut Context<Self>) {
        let Some(how) = self.how.clone() else { return };
        self.waits = Some(match how {
            How::Question(request, read) => {
                let answer = self.asker.get_or_insert_with(|| Asker::new(cx, Self::anew)).ask(request, read, cx);
                cx.spawn(async move |this, cx| {
                    let answer = answer.await;
                    // conformance: dropped-error — the program ends, and nobody waits for the answer
                    let _ = this.update(cx, |this, cx| this.ends(Ok(Some(answer)), cx));
                })
            }
            How::Job(spec, read) => {
                let begun = job::run(spec, read, cx);
                cx.spawn(async move |this, cx| {
                    let answer = match begun.await {
                        Ok(begun) => {
                            // conformance: dropped-error — the program ends, and nobody looks at the job
                            let _ = this.update(cx, |this, cx| this.began(begun.id, cx));
                            Ok(begun.ends.await)
                        }
                        Err(e) => Err(e),
                    };
                    // conformance: dropped-error — the program ends, and nobody waits for the answer
                    let _ = this.update(cx, |this, cx| this.ends(answer, cx));
                })
            }
        });
    }

    fn began(&mut self, id: JobId, cx: &mut Context<Self>) {
        let jobs = app::jobs(cx);
        self.job = Some((id, cx.new(|cx| One::new(&jobs, id, cx))));
        if self.another {
            self.cancels(cx);
        }
        cx.notify();
    }

    fn cancels(&self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.job {
            app::jobs(cx).update(cx, |jobs, cx| jobs.cancel(id, cx));
        }
    }

    /// Another agent came, or news was lost. A job is begun again only by the person.
    fn anew(&mut self, cx: &mut Context<Self>) {
        if matches!(self.how, Some(How::Question(..))) {
            self.begins(cx);
        }
    }

    /// `None`: somebody cancelled it. An error: the job did not begin.
    fn ends(&mut self, answer: Result<Option<Answer<T>>, CommandError>, cx: &mut Context<Self>) {
        (self.job, self.waits) = (None, None);
        if std::mem::take(&mut self.another) {
            self.begins(cx);
        } else {
            match answer {
                Ok(Some(answer)) => self.value.came(answer),
                Ok(None) => self.value.stopped(),
                Err(e) => self.value.refused(&e),
            }
        }
        cx.notify();
    }

    /// The last value, also an old one.
    pub fn last(&self) -> Option<&T> {
        last(&self.value)
    }
}

/// The job while there is one, and below it the value, or why there is none.
pub(super) fn drawn<T: Send + 'static, E: IntoElement>(
    id: &'static str,
    read: &Entity<Read<T>>,
    draw: impl FnOnce(&T) -> E,
    cx: &App,
) -> AnyElement {
    let (this, again) = (read.read(cx), read.clone());
    let value = this
        .value
        .draw_or(id, move |_, _, cx| again.update(cx, |read, cx| read.again(cx)), draw, cx);
    crate::pages::parts::column(Theme::get(cx).space.s3)
        .flex_1()
        .min_h(gpui::px(0.0))
        .children(this.job.as_ref().map(|(_, one)| one.clone()))
        .child(gpui::div().flex_1().min_h(gpui::px(0.0)).child(value))
        .into_any_element()
}

/// Reads it once more.
pub(super) fn refresh<T: Send + 'static>(id: &'static str, read: &Entity<Read<T>>, cx: &App) -> Button {
    let (off, read) = (read.read(cx).waits.is_some(), read.clone());
    Button::new(id, Kind::Ordinary, "Read again")
        .off(off)
        .on_click(move |_, _, cx| read.update(cx, |read, cx| read.again(cx)))
}
