//! A job of the agent, from the question to what it brought.

use super::{act_on, Anew, Answer, Of, Outcome};
use crate::app;
use crate::dto::CommandError;
use crate::link::AgentRun;
use dyno_core::jobs::{JobKind, JobOutput, JobSpec};
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_at::Wants;
use futures::channel::oneshot;
use futures::future::{select, Either, Shared};
use futures::FutureExt;
use gpui::{App, AppContext, AsyncApp, Entity, SharedString, Subscription, Task};
use paddock_desktop::jobs::{self, Ended, JobId, JobSnapshot, One};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

/// The agent has begun it.
#[must_use = "nobody waits for the job when this is dropped"]
pub struct Begun<T> {
    /// For [`One`], which shows how far it is, with "Cancel".
    pub id: JobId,
    /// What it brought, for a [`Live`](super::Live). `None`: somebody cancelled it.
    pub ends: Task<Option<Answer<T>>>,
}

/// Which message the person gets about the end of a job that no page in front of them waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// They asked for it, so also that it is done.
    HowItEnded,
    /// It only looks whether something newer is there.
    WhenItFailed,
}

/// Has the agent do `spec`. `read` takes the result apart; a result of another kind is an error. Whoever drops the task, or [`Begun`],
/// doesn't wait any more, also when the agent has not answered yet.
/// The agent does the same work only once at a time, so two that ask for the same get one job. The last one that leaves cancels it.
pub fn run<T: Send + 'static>(
    spec: JobSpec,
    read: fn(JobOutput) -> Option<T>,
    told_of: Told,
    cx: &mut App,
) -> Task<Result<Begun<T>, CommandError>> {
    run_as(spec, Wants::WhatIsKept, read, told_of, cx)
}

/// The same, with what the asker wants.
pub(super) fn run_as<T: Send + 'static>(
    spec: JobSpec,
    wants: Wants,
    read: fn(JobOutput) -> Option<T>,
    told_of: Told,
    cx: &mut App,
) -> Task<Result<Begun<T>, CommandError>> {
    let (tell, told) = oneshot::channel();
    // It goes on when nobody waits any more: somebody has to cancel the job then.
    let kind = spec.kind().slug();
    waits(cx, |waits| waits.asks(kind, told_of));
    cx.spawn(async move |cx| {
        let (job, of) = match begins(spec, wants, cx).await {
            Ok(begun) => begun,
            Err(e) => {
                cx.update(|cx| {
                    waits(cx, |waits| {
                        waits.is_answered(kind);
                        waits.is_over(kind, told_of);
                    })
                });
                // Nobody waits for the reason any more.
                let _ = tell.send(Err(e));
                return;
            }
        };
        let id = job.id;
        let (mut brings, brought) = oneshot::channel();
        let ends = cx
            .foreground_executor()
            .spawn(async move { brought.await.unwrap_or_else(|_| Some(Answer::new(Err(stopped()), None))) });
        let (ended, hears) = cx.update(|cx| {
            // In one step, so that its end never looks as if nobody waited.
            waits(cx, |waits| {
                waits.is_answered(kind);
                waits.joins(of.clone());
            });
            end_of(job, cx)
        });
        // Dropped here when nobody waits, and that is heard below.
        let _ = tell.send(Ok(Begun { id, ends }));
        let ended = match select(ended, brings.cancellation()).await {
            Either::Left((ended, _)) => ended,
            Either::Right(_) => {
                return cx.update(|cx| {
                    waits(cx, |waits| waits.is_over(kind, told_of));
                    leaves(of, cx);
                })
            }
        };
        // It has said how it ended, and the question for the result may outlast the program.
        drop(hears);
        cx.update(|cx| {
            waits(cx, |waits| {
                waits.is_over(kind, told_of);
                waits.leaves(&of);
            })
        });
        let result = match ended {
            Ok(Ended::Done) => Some(cx.update(|cx| result(of, read, cx)).await),
            Ok(Ended::Cancelled) => None,
            Ok(Ended::Failed(why) | Ended::Unknown(why)) => Some(of.answers(Err(CommandError::internal(why.to_string())))),
            Err(_) => Some(of.answers(Err(stopped()))),
        };
        // Nobody waits for it any more, and the job is over.
        let _ = brings.send(result);
    })
    .detach();
    cx.foreground_executor()
        .spawn(async move { told.await.unwrap_or_else(|_| Err(stopped())) })
}

/// So many cancelled jobs are remembered. Only an answer that was on its way when its job was cancelled needs them.
const CANCELLED: usize = 64;

/// Who waits for which job of the agent.
#[derive(Default)]
pub(super) struct Waits {
    waiting: HashMap<Of<u64>, usize>,
    /// The kinds of jobs that were asked for, before their number is known. A short one may end before the answer is here.
    asked: HashMap<&'static str, usize>,
    /// The kinds of jobs that only look whether something newer is there.
    silent: HashMap<&'static str, usize>,
    /// The jobs that were cancelled here because nobody waited any more, and when the agent has heard of it.
    cancelled: VecDeque<(Of<u64>, Shared<Task<()>>)>,
}

impl Waits {
    fn asks(&mut self, kind: &'static str, told: Told) {
        *self.asked.entry(kind).or_default() += 1;
        if told == Told::WhenItFailed {
            *self.silent.entry(kind).or_default() += 1;
        }
    }

    /// The job has ended, or nobody waits for it any more.
    fn is_over(&mut self, kind: &'static str, told: Told) {
        if let Some(silent) = self.silent.get_mut(kind).filter(|_| told == Told::WhenItFailed) {
            *silent = silent.saturating_sub(1);
        }
    }

    fn is_silent(&self, job: &JobSnapshot) -> bool {
        self.silent.get(&*job.kind.0).is_some_and(|silent| *silent > 0)
    }

    fn is_answered(&mut self, kind: &'static str) {
        if let Some(asked) = self.asked.get_mut(kind) {
            *asked = asked.saturating_sub(1);
        }
    }

    fn is_awaited(&self, job: &JobSnapshot, agent: Option<&AgentRun>) -> bool {
        self.asked.get(&*job.kind.0).is_some_and(|asked| *asked > 0)
            || agent.is_some_and(|agent| self.waiting.contains_key(&Of::new(agent.clone(), job.id.0)))
    }

    fn joins(&mut self, job: Of<u64>) {
        *self.waiting.entry(job).or_default() += 1;
    }

    /// `true`: it was the last one.
    fn leaves(&mut self, job: &Of<u64>) -> bool {
        let Some(waiting) = self.waiting.get_mut(job) else { return true };
        *waiting -= 1;
        let last = *waiting == 0;
        if last {
            self.waiting.remove(job);
        }
        last
    }
}

fn waits<R>(cx: &mut App, change: impl FnOnce(&mut Waits) -> R) -> R {
    super::link(cx).clone().update(cx, |link, _| change(&mut link.waits))
}

/// Somebody doesn't wait any more.
fn leaves(of: Of<u64>, cx: &mut App) {
    if !waits(cx, |waits| waits.leaves(&of)) {
        return;
    }
    let done = act_on(of.clone(), |id| Request::CancelJob { id }, heard, cx);
    let heard = cx.foreground_executor().spawn(async move {
        if let Some(e) = done.await.problem() {
            log::warn!("a job that nobody waits for could not be cancelled: {} ({:?})", e.message, e.code);
        }
    });
    let heard = heard.shared();
    // It goes on when it is not remembered any more.
    cx.foreground_executor().spawn(heard.clone()).detach();
    waits(cx, |waits| {
        waits.cancelled.push_back((of, heard));
        if waits.cancelled.len() > CANCELLED {
            waits.cancelled.pop_front();
        }
    });
}

/// Not found: it ended meanwhile, and says so itself.
fn heard(reply: Reply) -> Option<()> {
    matches!(reply, Reply::JobCancelled(_)).then_some(())
}

/// Begins the job, or joins the one that does the same.
async fn begins(spec: JobSpec, wants: Wants, cx: &mut AsyncApp) -> Result<(JobSnapshot, Of<u64>), CommandError> {
    let read = |reply| match reply {
        Reply::Job(job) => Some(JobSnapshot::from(*job)),
        _ => None,
    };
    #[cfg(test)]
    if let Some(()) = cx.update(|cx| {
        super::link(cx)
            .clone()
            .update(cx, |link, _| link.caught.as_mut().map(|all| all.push(spec.clone())))
    }) {
        return Err(CommandError::internal("A test keeps the jobs from the agent."));
    }
    let ask = |cx: &mut AsyncApp| cx.update(|cx| super::answer_to(Request::StartJob { spec: spec.clone() }, wants, None, read, cx));
    let mut answer = ask(cx).await;
    loop {
        let from = answer.from().cloned();
        let job = Outcome(answer).into_result()?;
        let Some(agent) = from else {
            return Err(CommandError::internal("Dyno's agent was started again meanwhile. Try again."));
        };
        let of = Of::new(agent, job.id.0);
        let is_same = |(cancelled, _): &&(Of<u64>, _)| *cancelled == of;
        let cancelled = cx.update(|cx| waits(cx, |waits| waits.cancelled.iter().find(is_same).map(|(_, heard)| heard.clone())));
        let Some(heard) = cancelled else { return Ok((job, of)) };
        // The answer was on its way when the last one left that job. As soon as the agent has heard of that, it begins another one.
        heard.await;
        cx.update(|cx| waits(cx, |waits| waits.cancelled.retain(|(cancelled, _)| *cancelled != of)));
        answer = ask(cx).await;
    }
}

/// The agent's jobs, as the kit shows them.
struct AgentsJobs {
    /// The agent that the jobs in sight are from.
    whose: Rc<RefCell<Option<AgentRun>>>,
}

impl jobs::Owner for AgentsJobs {
    fn jobs(&self, cx: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>> {
        let read = |reply| match reply {
            Reply::Jobs(all) => Some(all.into_iter().map(JobSnapshot::from).collect()),
            _ => None,
        };
        let asked = super::answer_to(Request::Jobs, Wants::WhatIsKept, None, read, cx);
        let whose = self.whose.clone();
        cx.foreground_executor().spawn(async move {
            let answer = asked.await;
            whose.replace(answer.from().cloned());
            Outcome(answer).into_result().map_err(|e| e.message.into())
        })
    }

    fn cancel(&self, id: JobId, cx: &mut App) -> Task<Result<(), SharedString>> {
        let Some(agent) = self.whose.borrow().clone() else {
            return Task::ready(Err("Dyno's agent was started again meanwhile.".into()));
        };
        let asked = act_on(Of::new(agent, id.0), |id| Request::CancelJob { id }, heard, cx);
        cx.foreground_executor()
            .spawn(async move { asked.await.into_result().map_err(|e| e.message.into()) })
    }

    fn is_awaited(&self, job: &JobSnapshot, cx: &App) -> bool {
        super::link(cx).read(cx).waits.is_awaited(job, self.whose.borrow().as_ref())
    }

    /// The agent's upkeep is asked for only when a page waits for it.
    fn is_asked_for(&self, job: &JobSnapshot, cx: &App) -> bool {
        if super::link(cx).read(cx).waits.is_silent(job) {
            return false;
        }
        !JobKind::from_slug(&job.kind.0).is_some_and(JobKind::is_upkeep) || self.is_awaited(job, cx)
    }
}

/// Follows the agent's jobs, for the status bar and for [`run`].
pub(crate) fn start(cx: &mut App) -> Entity<jobs::Jobs> {
    let owner = AgentsJobs { whose: Rc::default() };
    let whose = owner.whose.clone();
    let work = cx.new(|cx| jobs::Jobs::new(owner, [], cx));
    let news = super::link(cx).read(cx).news.clone();
    let (to, again) = (work.clone(), work.clone());
    cx.subscribe(&news, move |_, job: &Answer<JobSnapshot>, cx| {
        if job.from().is_some() {
            whose.replace(job.from().cloned());
        }
        if let Ok(job) = Outcome(job.clone()).into_result() {
            to.update(cx, |jobs, cx| jobs.hear([job], cx));
        }
    })
    .detach();
    cx.subscribe(&news, move |_, anew: &Anew, cx| {
        // Only another agent has forgotten its jobs.
        again.update(cx, |jobs, cx| if anew.another { jobs.begin_anew(cx) } else { jobs.ask(cx) });
    })
    .detach();
    work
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

fn result<T: Send + 'static>(of: Of<u64>, read: fn(JobOutput) -> Option<T>, cx: &App) -> Task<Answer<T>> {
    let read_output = |reply| match reply {
        Reply::JobOutput(output) => Some(*output),
        _ => None,
    };
    let output = act_on(of, |id| Request::JobResult { id }, read_output, cx);
    cx.foreground_executor().spawn(async move {
        let Outcome(output) = output.await;
        output.and_then(|output| read(output).ok_or_else(|| CommandError::internal("The agent gave the result of another job. Try again.")))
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
    use paddock_jobs::{JobError, JobState};

    const BLOCKER: &str = "WHO UID USER PID COMM WHAT WHY MODE\nPlayer 1000 sam 2210 player sleep Playing audio block\n";

    fn sleep(output: JobOutput) -> Option<SleepReport> {
        match output {
            JobOutput::Sleep(report) => Some(*report),
            _ => None,
        }
    }

    type Heard<T> = Rc<RefCell<Option<T>>>;

    /// Where the answer of a task will be.
    fn hears<T: 'static>(task: Task<T>, cx: &TestAppContext) -> Heard<T> {
        let heard = Heard::<T>::default();
        let to = heard.clone();
        cx.update(|cx| cx.spawn(async move |_| *to.borrow_mut() = Some(task.await)).detach());
        heard
    }

    fn told<T: 'static>(stage: &Stage, task: Task<T>) -> T {
        let heard = hears(task, &stage.cx);
        stage.until("it is answered", || heard.borrow().is_some());
        heard.take().unwrap()
    }

    /// What the job brought. It has to be from an agent that is known, else it would never look current.
    fn brought<T>(ends: Option<Answer<T>>) -> Option<Result<T, CommandError>> {
        let answer = ends?;
        assert!(answer.from().is_some());
        Some(Outcome(answer).into_result())
    }

    fn begins(stage: &Stage) -> Task<Result<Begun<SleepReport>, CommandError>> {
        stage.cx.update(|cx| run(JobSpec::SleepBlockers, sleep, Told::HowItEnded, cx))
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
        let report = brought(told(&stage, begun.ends)).unwrap().unwrap();
        assert_eq!(report.blockers.items().map(<[_]>::len), Some(1), "{report:?}");
        let begun = told(
            &stage,
            stage
                .cx
                .update(|cx| run::<()>(JobSpec::SleepBlockers, |_| None, Told::HowItEnded, cx)),
        )
        .unwrap();
        let why = brought(told(&stage, begun.ends)).unwrap().unwrap_err().message;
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
        let refused = told(
            &stage,
            stage.cx.update(|cx| run(JobSpec::FindFiles { query }, Some, Told::HowItEnded, cx)),
        );
        assert_eq!(
            refused.err().unwrap().message,
            "Choose the folder with the Choose folder button first."
        );
        let gone = ProcessRef {
            pid: 4,
            started: Some(Timestamp(1)),
        };
        let source = HashSource::Process(gone);
        let begun = told(
            &stage,
            stage.cx.update(|cx| run(JobSpec::FileHash { source }, Some, Told::HowItEnded, cx)),
        )
        .unwrap();
        let why = brought(told(&stage, begun.ends)).unwrap().unwrap_err().message;
        let jobs = stage.agent.shared().jobs.statuses();
        let job = JobSnapshot::from(jobs.into_iter().find(|j| j.id == begun.id.0).unwrap());
        assert!(matches!(&job.state, JobState::Failed { message, .. } if *message == why), "{job:?}");
    }

    #[gpui::test]
    fn a_cancelled_job_brings_nothing(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let (tools, goes_on) = Tools::held([("systemd-inhibit", BLOCKER)]);
        stage.agent.tools("linux", tools.clone());
        let begun = told(&stage, begins(&stage)).unwrap();
        // Cancelled before that, the job would end at once.
        stage.until("the tool runs", || tools.have_begun());
        let (id, ends) = (begun.id, hears(begun.ends, &stage.cx));
        stage.cx.update(|cx| app::jobs(cx).update(cx, |jobs, cx| jobs.cancel(id, cx)));
        stage.until("the agent heard of it", || is_cancelled(&stage, id.0));
        assert!(ends.borrow().is_none(), "the tool has not answered");
        drop(goes_on);
        stage.until("it ended", || ends.borrow().is_some());
        assert!(ends.take().unwrap().is_none());
    }

    /// The agent answers the same question with the job that runs, unless that one was cancelled.
    fn is_cancelled(stage: &Stage, id: u64) -> bool {
        let shared = stage.agent.shared();
        shared.jobs.start(&shared, JobSpec::SleepBlockers).unwrap().id != id
    }

    /// The page that asked shows it, so no message lies over it.
    #[gpui::test]
    fn only_a_job_that_no_page_waits_for_is_told(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        stage.agent.tools("linux", Tools::new([("systemd-inhibit", BLOCKER)]));
        // Somebody who works in another program sees neither the page nor its answer.
        let front = |w: gpui::AnyWindowHandle| stage.cx.update(|cx| w.update(cx, |_, w, _| w.activate_window()).unwrap());
        front(stage.main().window());
        let is_told = || stage.main().shows("Reading sleep blockers: done");
        stage.main().click("alarms");
        for _ in 0..3 {
            let begun = told(&stage, begins(&stage)).unwrap();
            assert!(brought(told(&stage, begun.ends)).unwrap().is_ok());
            stage.cx.run_until_parked();
            assert!(!is_told());
        }
        let shared = stage.agent.shared();
        shared.jobs.start(&shared, JobSpec::SleepBlockers).unwrap();
        stage.until("the agent's own is told", is_told);
    }

    /// The agent keeps its lists ready by itself. The person hears of it when that failed.
    #[gpui::test]
    fn the_upkeep_of_the_agent_is_told_only_when_it_fails(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        stage.main().click("alarms");
        let ends = |id, kind: JobKind, end: Result<(), JobError>| {
            #[derive(Default)]
            struct Last(std::sync::Mutex<Option<JobSnapshot>>);
            impl jobs::EventSink for Last {
                fn emit(&self, job: &JobSnapshot) {
                    *self.0.lock().unwrap() = Some(job.clone());
                }
            }
            let last = std::sync::Arc::new(Last::default());
            let job = jobs::JobRegistry::new(last.clone()).register(kind.slug(), kind.title(), None);
            // Its end is in the snapshot.
            drop(job.run(|_| end));
            let job = last.0.lock().unwrap().take().unwrap();
            stage
                .cx
                .update(|cx| app::jobs(cx).update(cx, |jobs, cx| jobs.hear([JobSnapshot { id: JobId(id), ..job }], cx)));
            stage.cx.run_until_parked();
        };
        ends(7001, JobKind::RebuildIntel, Ok(()));
        ends(7002, JobKind::SleepBlockers, Ok(()));
        assert!(!stage.main().shows("Preparing your IP lists: done") && stage.main().shows("Reading sleep blockers: done"));
        ends(
            7003,
            JobKind::RebuildIntel,
            Err(JobError::Failed("The list could not be read.".into())),
        );
        assert!(stage.main().shows("Preparing your IP lists failed"));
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

    /// Two places wait for the same work, and only one of them is left.
    #[gpui::test]
    fn a_job_goes_on_until_the_last_one_leaves(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let goes_on = held(&stage);
        let first = told(&stage, begins(&stage)).unwrap();
        let second = told(&stage, begins(&stage)).unwrap();
        assert_eq!(first.id, second.id, "the agent does it once");
        drop(first);
        stage.cx.run_until_parked();
        // A wrong cancel may still be on its way to the agent, so it is looked for where it begins.
        let cancels = stage.cx.update(|cx| waits(cx, |waits| waits.cancelled.len()));
        assert_eq!(cancels, 0, "the other one still waits");
        assert!(!is_cancelled(&stage, second.id.0));
        let ends = hears(second.ends, &stage.cx);
        drop(goes_on);
        stage.until("it ended", || ends.borrow().is_some());
        assert_eq!(
            brought(ends.take().unwrap()).unwrap().unwrap().blockers.items().map(<[_]>::len),
            Some(1)
        );
    }

    /// The page is left and opened again before the agent has heard that nobody waits.
    #[gpui::test]
    fn whoever_comes_back_at_once_gets_a_job_that_is_not_cancelled(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let goes_on = held(&stage);
        let first = told(&stage, begins(&stage)).unwrap();
        // The answer names the first job, which was cancelled, and the agent has not heard of that yet.
        let (hears_it, it_hears) = oneshot::channel::<()>();
        let heard = stage.cx.update(|cx| {
            let heard = cx.foreground_executor().spawn(async move { it_hears.await.unwrap_or(()) }).shared();
            let of = Of::new(super::super::standing(cx).agent.unwrap(), first.id.0);
            waits(cx, |waits| waits.cancelled.push_back((of, heard.clone())));
            heard
        });
        let known = heard.strong_count();
        let again = hears(begins(&stage), &stage.cx);
        stage.until("the answer is here", || again.borrow().is_some() || heard.strong_count() > known);
        let first = {
            let id = first.id;
            drop(first);
            id
        };
        stage.until("the agent has cancelled it", || is_cancelled(&stage, first.0));
        drop(hears_it);
        stage.until("it is answered", || again.borrow().is_some());
        let second = again.take().unwrap().unwrap();
        assert_ne!(second.id, first);
        assert!(!is_cancelled(&stage, second.id.0));
        let ends = hears(second.ends, &stage.cx);
        drop(goes_on);
        stage.until("it ended", || ends.borrow().is_some());
        assert!(ends.take().unwrap().is_some(), "nobody cancelled this one");
    }

    #[gpui::test]
    fn a_job_whose_agent_went_does_not_look_cancelled(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        let _goes_on = held(&stage);
        let begun = told(&stage, begins(&stage)).unwrap();
        let ends = hears(begun.ends, &stage.cx);
        stage.cx.update(|cx| app::jobs(cx).update(cx, |jobs, cx| jobs.begin_anew(cx)));
        stage.until("it is said", || ends.borrow().is_some());
        let why = brought(ends.take().unwrap()).unwrap().unwrap_err().message;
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
