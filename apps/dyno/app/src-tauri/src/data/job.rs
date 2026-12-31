//! A job of the agent, from the question to what it brought.

use super::ask;
use crate::app;
use crate::dto::CommandError;
use dyno_core::jobs::{JobOutput, JobSpec};
use dyno_core::protocol::{Reply, Request};
use futures::channel::oneshot;
use futures::future::{select, Either};
use gpui::{App, AppContext, Subscription, Task};
use paddock_desktop::jobs::{Ended, JobId, JobSnapshot, One};

/// The agent has begun it.
#[must_use = "the job is cancelled when this is dropped"]
pub struct Begun<T> {
    /// For [`One`], which shows how far it is, with "Cancel".
    pub id: JobId,
    /// What it brought. `None`: somebody cancelled it.
    pub ends: Task<Result<Option<T>, CommandError>>,
}

/// Has the agent do `spec`. `read` takes the result apart; a result of another kind is an error. Whoever drops the task, or [`Begun`],
/// cancels the job, also when the agent has not answered yet.
/// The agent does the same work only once at a time, so two that ask for the same get one job, and one that cancels it does so for both.
pub fn run<T: Send + 'static>(spec: JobSpec, read: fn(JobOutput) -> Option<T>, cx: &mut App) -> Task<Result<Begun<T>, CommandError>> {
    let started = ask(
        Request::StartJob { spec },
        |reply| match reply {
            Reply::Job(job) => Some(JobSnapshot::from(*job)),
            _ => None,
        },
        cx,
    );
    let (tell, told) = oneshot::channel();
    // It goes on when nobody waits any more: somebody has to cancel the job then.
    cx.spawn(async move |cx| {
        let job = match started.await {
            Ok(job) => job,
            Err(e) => {
                // Nobody waits for the reason any more.
                let _ = tell.send(Err(e));
                return;
            }
        };
        let id = job.id;
        let (mut brings, brought) = oneshot::channel();
        let ends = cx
            .foreground_executor()
            .spawn(async move { brought.await.unwrap_or_else(|_| Err(stopped())) });
        let (ended, _hears) = cx.update(|cx| end_of(job, cx));
        // Dropped here when nobody waits, and that cancels it below.
        let _ = tell.send(Ok(Begun { id, ends }));
        let ended = match select(ended, brings.cancellation()).await {
            Either::Left((ended, _)) => ended,
            Either::Right(_) => {
                cx.update(|cx| app::jobs(cx).update(cx, |jobs, cx| jobs.cancel(id, cx)));
                return;
            }
        };
        let result = match ended {
            Ok(Ended::Done) => cx.update(|cx| result(id, read, cx)).await.map(Some),
            Ok(Ended::Cancelled) => Ok(None),
            Ok(Ended::Failed(why) | Ended::Unknown(why)) => Err(CommandError::internal(why.to_string())),
            Err(_) => Err(stopped()),
        };
        // Nobody waits for it any more, and the job is over.
        let _ = brings.send(result);
    })
    .detach();
    cx.foreground_executor()
        .spawn(async move { told.await.unwrap_or_else(|_| Err(stopped())) })
}

/// Tells once how the job ends, for as long as the subscription lives.
fn end_of(job: JobSnapshot, cx: &mut App) -> (oneshot::Receiver<Ended>, Subscription) {
    let jobs = app::jobs(cx);
    let id = job.id;
    // The news of its end may have come before the agent's answer, so the job is known first and looked at once.
    jobs.update(cx, |jobs, cx| jobs.hear([job], cx));
    let one = cx.new(|cx| One::new(&jobs, id, cx));
    let (tell, told) = oneshot::channel();
    let mut tell = Some(tell);
    let mut look = move |cx: &App| {
        if let Some(ended) = one.read(cx).ended(cx) {
            // Nobody listens when it was cancelled from here.
            let _ = tell.take().map(|tell| tell.send(ended));
        }
    };
    look(cx);
    (told, cx.observe(&jobs, move |_, cx| look(cx)))
}

fn result<T: Send + 'static>(id: JobId, read: fn(JobOutput) -> Option<T>, cx: &App) -> Task<Result<T, CommandError>> {
    let output = ask(
        Request::JobResult { id: id.0 },
        |reply| match reply {
            Reply::JobOutput(output) => Some(*output),
            _ => None,
        },
        cx,
    );
    cx.foreground_executor().spawn(async move {
        read(output.await?).ok_or_else(|| CommandError::internal("The agent gave the result of another job. Try again."))
    })
}

fn stopped() -> CommandError {
    CommandError::internal("Dyno stopped before the job ended.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::Stage;
    use crate::testrig::Tools;
    use dyno_core::extras::files::{FinderMode, FinderQuery};
    use dyno_core::extras::sleep::SleepReport;
    use dyno_core::process::ProcessRef;
    use dyno_core::time::Timestamp;
    use dyno_core::weblinks::HashSource;
    use gpui::TestAppContext;
    use paddock_jobs::JobState;
    use std::cell::RefCell;
    use std::rc::Rc;

    const BLOCKER: &str = "WHO UID USER PID COMM WHAT WHY MODE\nPlayer 1000 sam 2210 player sleep Playing audio block\n";

    fn sleep(output: JobOutput) -> Option<SleepReport> {
        match output {
            JobOutput::Sleep(report) => Some(*report),
            _ => None,
        }
    }

    type Answer<T> = Rc<RefCell<Option<Result<T, CommandError>>>>;

    /// Where the answer of a task will be.
    fn hears<T: 'static>(task: Task<Result<T, CommandError>>, cx: &TestAppContext) -> Answer<T> {
        let heard = Answer::<T>::default();
        let to = heard.clone();
        cx.update(|cx| cx.spawn(async move |_| *to.borrow_mut() = Some(task.await)).detach());
        heard
    }

    fn told<T: 'static>(stage: &Stage, task: Task<Result<T, CommandError>>) -> Result<T, CommandError> {
        let heard = hears(task, &stage.cx);
        stage.until("it is answered", || heard.borrow().is_some());
        let answer = heard.take().unwrap();
        answer
    }

    fn begins(stage: &Stage) -> Task<Result<Begun<SleepReport>, CommandError>> {
        stage.cx.update(|cx| run(JobSpec::SleepBlockers, sleep, cx))
    }

    /// A tool of the agent that answers when the sender is dropped.
    fn held(stage: &Stage) -> std::sync::mpsc::Sender<()> {
        let (tools, goes_on) = Tools::held([("systemd-inhibit", BLOCKER)]);
        stage.agent.tools("linux", tools);
        goes_on
    }

    #[gpui::test]
    fn a_job_brings_what_it_found(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        stage.agent.tools("linux", Tools::new([("systemd-inhibit", BLOCKER)]));
        let begun = told(&stage, begins(&stage)).unwrap();
        let report = told(&stage, begun.ends).unwrap().unwrap();
        assert_eq!(report.blockers.len(), 1, "{report:?}");
        let begun = told(&stage, stage.cx.update(|cx| run::<()>(JobSpec::SleepBlockers, |_| None, cx))).unwrap();
        let why = told(&stage, begun.ends).unwrap_err().message;
        assert_eq!(why, "The agent gave the result of another job. Try again.");
    }

    #[gpui::test]
    fn a_job_that_fails_or_does_not_begin_says_why(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let query = FinderQuery {
            folder: "/not/chosen".into(),
            mode: FinderMode::Large,
            min_bytes: 1,
        };
        let refused = told(&stage, stage.cx.update(|cx| run(JobSpec::FindFiles { query }, Some, cx)));
        assert_eq!(
            refused.err().unwrap().message,
            "Choose the folder with the Choose folder button first."
        );
        let gone = ProcessRef {
            pid: 4,
            started: Some(Timestamp(1)),
        };
        let source = HashSource::Process(gone);
        let begun = told(&stage, stage.cx.update(|cx| run(JobSpec::FileHash { source }, Some, cx))).unwrap();
        let why = told(&stage, begun.ends).unwrap_err().message;
        let jobs = stage.agent.shared().jobs.statuses();
        let job = JobSnapshot::from(jobs.into_iter().find(|j| j.id == begun.id.0).unwrap());
        assert!(matches!(&job.state, JobState::Failed { message, .. } if *message == why), "{job:?}");
    }

    #[gpui::test]
    fn a_cancelled_job_brings_nothing(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let goes_on = held(&stage);
        let begun = told(&stage, begins(&stage)).unwrap();
        let (id, ends) = (begun.id, hears(begun.ends, &stage.cx));
        stage.cx.update(|cx| app::jobs(cx).update(cx, |jobs, cx| jobs.cancel(id, cx)));
        stage.until("the agent heard of it", || is_cancelled(&stage, id.0));
        assert!(ends.borrow().is_none(), "the tool has not answered");
        drop(goes_on);
        stage.until("it ended", || ends.borrow().is_some());
        assert_eq!(ends.take(), Some(Ok(None)));
    }

    /// The agent answers the same question with the job that runs, unless that one was cancelled.
    fn is_cancelled(stage: &Stage, id: u64) -> bool {
        let shared = stage.agent.shared();
        shared.jobs.start(&shared, JobSpec::SleepBlockers).unwrap().id != id
    }

    /// The page may go before the agent has answered, and after it.
    #[gpui::test]
    fn a_job_that_nobody_waits_for_is_cancelled(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let _goes_on = held(&stage);
        drop(begins(&stage));
        // The agent has jobs of its own too.
        let ours = JobSpec::SleepBlockers.kind().slug();
        let first = || {
            let all = stage.agent.shared().jobs.statuses();
            all.iter().find(|j| j.kind == ours).map(|j| j.id)
        };
        stage.until("the agent began it", || first().is_some());
        let first = first().unwrap();
        stage.until("the first is cancelled", || is_cancelled(&stage, first));
        // The question above began another one, and this is answered with it.
        let begun = told(&stage, begins(&stage)).unwrap();
        assert!(!is_cancelled(&stage, begun.id.0), "somebody waits for it");
        let second = begun.id.0;
        drop(begun);
        stage.until("the second is cancelled", || is_cancelled(&stage, second));
    }

    #[gpui::test]
    fn a_job_whose_agent_went_does_not_look_cancelled(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let _goes_on = held(&stage);
        let begun = told(&stage, begins(&stage)).unwrap();
        let ends = hears(begun.ends, &stage.cx);
        stage.cx.update(|cx| app::jobs(cx).update(cx, |jobs, cx| jobs.begin_anew(cx)));
        stage.until("it is said", || ends.borrow().is_some());
        let why = ends.take().unwrap().unwrap_err().message;
        assert_eq!(why, "The part of the program that did this work was started again meanwhile.");
    }

    /// A short job is over before the agent's answer to its beginning is here.
    #[gpui::test]
    fn an_end_that_came_before_the_answer_is_not_missed(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let job = |state, seq| JobSnapshot {
            id: JobId(77),
            kind: paddock_jobs::JobKind("sleep-blockers".into()),
            title: "Reading sleep blockers".into(),
            subject: None,
            state,
            seq,
            elapsed_ms: 0,
            eta_ms: None,
            cancellable: true,
            not_cancellable_reason: None,
        };
        let (ended, _hears) = stage.cx.update(|cx| {
            app::jobs(cx).update(cx, |jobs, cx| jobs.hear([job(JobState::Done, 5)], cx));
            end_of(job(JobState::Queued, 1), cx)
        });
        let ends = hears(
            stage
                .cx
                .update(|cx| cx.foreground_executor().spawn(async move { ended.await.map_err(|_| stopped()) })),
            &stage.cx,
        );
        stage.cx.run_until_parked();
        assert_eq!(ends.take(), Some(Ok(Ended::Done)));
    }
}
