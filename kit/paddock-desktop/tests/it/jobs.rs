//! Long work in a page, in the list and in the status bar.

use futures::channel::oneshot;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Task, TestAppContext, VisualTestContext,
    WeakEntity, Window, div, px,
};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::jobs::{self, About, Act, Ended, JobId, JobRegistry, JobSnapshot, Jobs, Kind, List, One, Owner, Place, Status};
use paddock_desktop::notices::{self, FakeToaster, Program, SharedOsSettings, SystemClock};
use paddock_desktop::windows::{self, Opening};
use paddock_jobs::{FakeClock, JobContext, JobError, JobState, Phase};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A window with the status bar, and one job or all of them in its page.
struct Main {
    jobs: Entity<Jobs>,
    status: Entity<Status>,
    list: Option<Entity<List>>,
    one: Option<Entity<One>>,
    drawn: Rc<Cell<u32>>,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(self.drawn.get() + 1);
        let content = div().size_full().children(self.list.clone()).children(self.one.clone());
        // On the left, where a panel that is wider than its button would leave the window.
        Frame::new("Test").status(self.status.clone(), "Ready").child(content)
    }
}

struct Seen {
    cx: TestAppContext,
    main: WeakEntity<Main>,
    page: Rc<Page>,
    drawn: Rc<Cell<u32>>,
}

impl Seen {
    fn new(cx: &TestAppContext, jobs: impl FnOnce(&mut Context<Jobs>) -> Jobs + 'static) -> Self {
        let made = Rc::new(Cell::new(None));
        let (main, drawn) = (made.clone(), Rc::<Cell<u32>>::default());
        let count = drawn.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            let program = Program {
                show: Box::new(|_| {}),
                actions: Vec::new(),
                settings: SharedOsSettings::default(),
                list: None,
                file: None,
                clock: Arc::new(SystemClock),
            };
            notices::start(program, Arc::<FakeToaster>::default(), cx);
            drop(windows::show("main", window_options(), cx, move |_, cx| {
                let main = cx.new(|cx| {
                    let jobs = cx.new(jobs);
                    Main {
                        status: cx.new(|cx| Status::new(&jobs, cx)),
                        jobs,
                        list: None,
                        one: None,
                        drawn: count,
                    }
                });
                made.set(Some(main.downgrade()));
                main
            }));
        });
        cx.run_until_parked();
        let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        page.resize(900.0, 700.0);
        cx.update(|cx| windows::to_front("main", cx));
        cx.run_until_parked();
        Self {
            main: main.take().unwrap(),
            cx,
            page: Rc::new(page),
            drawn,
        }
    }

    fn change(&mut self, f: impl FnOnce(&mut Main, &mut Context<Main>)) {
        self.main
            .update(&mut self.cx, |main, cx| {
                f(main, cx);
                cx.notify();
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    fn with_list(mut self) -> Self {
        self.change(|main, cx| main.list = Some(cx.new(|cx| List::new(&main.jobs, cx))));
        self
    }

    /// A second window with the same jobs and a list of them.
    fn second(&self) -> Page {
        let jobs = self.cx.read(|cx| self.main.upgrade().unwrap().read(cx).jobs.clone());
        let cx = self.cx.clone();
        drop(cx.update(|cx| {
            windows::show("second", window_options(), cx, move |_, cx| {
                cx.new(|cx| Main {
                    status: cx.new(|cx| Status::new(&jobs, cx)),
                    list: Some(cx.new(|cx| List::new(&jobs, cx))),
                    jobs,
                    one: None,
                    drawn: Rc::default(),
                })
            })
        }));
        cx.run_until_parked();
        let page = Page::new("second", cx.read(|cx| windows::get("second", cx)).unwrap(), &cx);
        page.resize(900.0, 700.0);
        cx.update(|cx| windows::to_front("main", cx));
        cx.run_until_parked();
        page
    }

    fn opening(&self, name: &'static str) -> Opening {
        self.cx.read(|cx| windows::opening(name, cx)).unwrap()
    }

    fn jobs(&mut self, f: impl FnOnce(&mut Jobs, &mut Context<Jobs>)) {
        self.change(|main, cx| main.jobs.update(cx, f));
    }

    fn after_seconds(&self, seconds: u64) {
        self.cx.executor().advance_clock(Duration::from_secs(seconds));
        self.cx.run_until_parked();
    }
}

/// A program that runs its jobs itself.
struct Here {
    seen: Seen,
    registry: Arc<JobRegistry>,
    clock: Arc<FakeClock>,
    again: Rc<Cell<u32>>,
}

impl Here {
    fn new(cx: &TestAppContext) -> Self {
        let (sink, news) = jobs::news();
        let clock = Arc::new(FakeClock::at_wall_ms(1_798_444_800_000));
        let registry = Arc::new(JobRegistry::with_clock(sink, clock.clone(), 100));
        let again = Rc::<Cell<u32>>::default();
        let (owner, count) = (registry.clone(), again.clone());
        let seen = Seen::new(cx, move |cx| {
            let again = Act::simple(move |_, _| count.set(count.get() + 1));
            let copy = Kind::new("copy", "Copy")
                .left("The files that were copied stay.")
                .again(move |_| Some(again.clone()));
            Jobs::new(owner, [copy], cx).hears(news, cx)
        });
        Self {
            seen,
            registry,
            clock,
            again,
        }
    }

    fn begin(&self, title: &str) -> JobContext {
        let job = self.registry.register("copy", title, Some("3 folders"));
        job.reporter().start();
        self.seen.cx.run_until_parked();
        job
    }

    fn told(&self) {
        self.clock.advance_ms(1_000);
        self.seen.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_job_shows_each_phase_and_stops_in_any(cx: &mut TestAppContext) {
    let mut app = Here::new(cx);
    app.seen = app.seen.with_list();
    let page = app.seen.page.clone();
    assert!(page.shows("jobs-empty"));
    let job = app.begin("Copy recordings");
    assert!(!page.shows("jobs-empty"));
    assert!(page.shows("Starting, 0 s") && page.shows("job-cancel-1") && !page.shows("job-bar-1"));
    job.phase(Phase::discovering("find", "Finding files"));
    job.add(7);
    app.told();
    job.add(5);
    app.told();
    assert!(page.shows("Finding files, 12 so far, 1 s"), "the count and the time grow");
    job.phase(Phase::items("copy", "Copying", 40));
    job.set(10);
    app.told();
    job.set(20);
    app.told();
    assert!(page.shows("job-bar-1"));
    // The registry takes it as it comes, the person sees no step back.
    job.set(3);
    app.told();
    job.set(4);
    app.told();
    page.click("job-cancel-1");
    assert!(job.check().is_err(), "the job was told");
    assert!(page.shows("job-cancel-1"), "it is still at work");
    drop(job.run(|job| job.check()));
    app.told();
    assert!(!page.shows("job-cancel-1"));
    assert!(page.shows("It stopped at: Copying, 20 of 40. The files that were copied stay."));
}

#[gpui::test]
fn a_job_that_failed_says_why_and_begins_again(cx: &mut TestAppContext) {
    let mut app = Here::new(cx);
    app.seen = app.seen.with_list();
    let job = app.begin("Copy recordings");
    let end: Result<(), _> = job.run(|job| {
        job.phase(Phase::items("copy", "Copying", 40));
        Err(JobError::Failed("The disk is full.".into()))
    });
    assert!(end.is_err());
    app.told();
    let page = &app.seen.page;
    assert!(page.shows("The disk is full. It stopped at: Copying, 0 of 40."));
    page.click("job-again-1");
    assert_eq!(app.again.get(), 1);
}

#[gpui::test]
fn time_goes_on_only_while_a_job_runs(cx: &mut TestAppContext) {
    let mut app = Here::new(cx);
    app.seen = app.seen.with_list();
    let job = app.begin("Copy recordings");
    let before = app.seen.drawn.get();
    app.seen.after_seconds(3);
    assert!(app.seen.drawn.get() >= before + 3, "the window draws it by itself");
    assert!(app.seen.page.shows("Starting, 3 s"));
    app.seen.after_seconds(7);
    assert!(app.seen.page.shows("Still working. This step takes longer than usual."));
    drop(job.run(|_| Ok(())));
    app.told();
    let before = app.seen.drawn.get();
    app.seen.after_seconds(5);
    assert_eq!(app.seen.drawn.get(), before);
}

#[gpui::test]
fn a_message_tells_an_end_that_nobody_saw(cx: &mut TestAppContext) {
    let mut app = Here::new(cx);
    let done = |app: &Here, title: &str| {
        let job = app.begin(title);
        let id = job.id();
        (id, move || drop(job.run(|_| Ok(()))))
    };
    let (_, end) = done(&app, "Copy recordings");
    end();
    app.told();
    let page = app.seen.page.clone();
    assert!(page.shows("Copy recordings: done"));
    // The page that began a job shows its end itself.
    let (id, end) = done(&app, "Copy reports");
    app.seen
        .change(|main, cx| main.one = Some(cx.new(|cx| One::new(&main.jobs, id, cx))));
    end();
    app.told();
    assert!(page.shows("job-row-2") && !page.shows("job-row-1") && !page.shows("Copy reports: done"));
    // Another one is not on that page, and after the person left it neither is this.
    let (_, end) = done(&app, "Copy notes");
    end();
    app.told();
    assert!(page.shows("Copy notes: done"));
    let (id, end) = done(&app, "Copy pictures");
    app.seen
        .change(|main, cx| main.one = Some(cx.new(|cx| One::new(&main.jobs, id, cx))));
    app.seen.change(|main, _| main.one = None);
    end();
    app.told();
    assert!(page.shows("Copy pictures: done"));
    // Its time was over, and nobody did that.
    let limit = Duration::from_secs(60);
    // clock: data — the registry asks the test's own clock, which is moved on below
    let job = app.registry.register_with_deadline("copy", "Copy films", None, limit);
    job.reporter().start();
    app.clock.advance_ms(60_000);
    drop(job.run(|job| job.check()));
    app.told();
    assert!(page.shows("Copy films was stopped, its time was over"));
    // Whoever cancels knows it.
    let job = app.begin("Copy music");
    JobRegistry::cancel(&app.registry, job.id());
    drop(job.run(|job| job.check()));
    app.told();
    assert!(!page.shows("Copy music was stopped, its time was over") && !page.shows("Copy music: done"));
}

#[gpui::test]
fn the_status_bar_opens_the_jobs_and_the_keyboard_comes_back(cx: &mut TestAppContext) {
    let app = Here::new(cx);
    let page = &app.seen.page;
    let job = app.begin("Copy recordings");
    job.phase(Phase::items("copy", "Copying", 4));
    app.told();
    assert!(!page.shows("jobs-status-panel"));
    page.click("jobs-status");
    assert!(page.shows("jobs-status-panel") && page.shows("job-row-1"));
    let (panel, button) = (page.bounds("jobs-status-panel").unwrap(), page.bounds("jobs-status").unwrap());
    assert!(panel.bottom() <= button.top() && panel.right() <= px(900.0));
    page.press("escape");
    assert!(!page.shows("jobs-status-panel"));
    page.press("enter");
    assert!(page.shows("jobs-status-panel"), "the keyboard is on the button again");
    // The button closes it, and so does a click beside it.
    page.click("jobs-status");
    assert!(!page.shows("jobs-status-panel"));
    page.click("jobs-status");
    page.click("window-title");
    assert!(!page.shows("jobs-status-panel"));
    // Whoever has the panel open needs no message.
    page.click("jobs-status");
    drop(job.run(|_| Ok(())));
    app.told();
    assert!(!page.shows("Copy recordings: done"));
    // Not once it is closed.
    page.press("escape");
    drop(app.begin("Copy notes").run(|_| Ok(())));
    app.told();
    assert!(page.shows("Copy notes: done"));
}

#[gpui::test]
fn the_panel_stays_in_a_narrow_window(cx: &mut TestAppContext) {
    let app = Here::new(cx);
    let page = &app.seen.page;
    page.resize(300.0, 400.0);
    page.click("jobs-status");
    let panel = page.bounds("jobs-status-panel").unwrap();
    assert!(
        panel.left() > px(0.0) && panel.right() < px(300.0),
        "not at the very edge: {panel:?}"
    );
}

type Answer<T> = oneshot::Sender<Result<T, SharedString>>;

/// Another program that runs the jobs and answers when the test says so.
#[derive(Clone, Default)]
struct Agent {
    lists: Rc<RefCell<Vec<Answer<Vec<JobSnapshot>>>>>,
    cancels: Rc<RefCell<Vec<Answer<()>>>>,
    /// What a page waits for.
    awaited: Rc<Cell<Option<JobId>>>,
    /// It posts the messages of its jobs itself.
    posts: Rc<Cell<bool>>,
    /// What it does by itself.
    own: Rc<Cell<Option<JobId>>>,
    /// What it says of its jobs, and where they wait.
    about: Rc<RefCell<HashMap<JobId, About>>>,
    line: Rc<RefCell<Vec<JobId>>>,
    /// What it was told.
    saw: Rc<RefCell<Vec<JobId>>>,
    forgot: Rc<RefCell<Vec<JobId>>>,
    forgets: Rc<RefCell<Vec<Answer<()>>>>,
}

fn answer<T: Send + 'static>(to: &RefCell<Vec<Answer<T>>>, cx: &App) -> Task<Result<T, SharedString>> {
    let (tell, told) = oneshot::channel();
    to.borrow_mut().push(tell);
    cx.background_spawn(async move { told.await.unwrap_or_else(|_| Err("The agent went away.".into())) })
}

impl Owner for Agent {
    fn jobs(&self, cx: &mut App) -> Task<Result<Vec<JobSnapshot>, SharedString>> {
        answer(&self.lists, cx)
    }

    fn cancel(&self, _: JobId, cx: &mut App) -> Task<Result<(), SharedString>> {
        answer(&self.cancels, cx)
    }

    fn about(&self, job: &JobSnapshot, _: &App) -> About {
        self.about.borrow().get(&job.id).copied().unwrap_or_default()
    }

    fn place(&self, job: &JobSnapshot, _: &App) -> Option<Place> {
        let line = self.line.borrow();
        let at = line.iter().position(|id| *id == job.id)?;
        Some(Place { at, of: line.len() })
    }

    fn move_by_one(&self, id: JobId, sooner: bool, _: &mut App) -> jobs::Answer {
        let mut line = self.line.borrow_mut();
        let at = line.iter().position(|one| *one == id).unwrap();
        line.swap(at, if sooner { at - 1 } else { at + 1 });
        Task::ready(Ok(()))
    }

    fn saw(&self, jobs: &[JobId], _: &mut App) {
        self.saw.borrow_mut().extend(jobs);
    }

    fn forget(&self, jobs: &[JobId], cx: &mut App) -> jobs::Answer {
        self.forgot.borrow_mut().extend(jobs);
        answer(&self.forgets, cx)
    }

    fn is_awaited(&self, job: &JobSnapshot, _: &App) -> bool {
        self.awaited.get() == Some(job.id)
    }

    fn posts_messages(&self) -> bool {
        self.posts.get()
    }

    fn is_asked_for(&self, job: &JobSnapshot, _: &App) -> bool {
        self.own.get() != Some(job.id)
    }
}

impl Agent {
    fn lists(&self, answer: Result<Vec<JobSnapshot>, &str>, seen: &Seen) {
        let tell = self.lists.borrow_mut().remove(0);
        tell.send(answer.map_err(|why| why.to_owned().into())).unwrap();
        seen.cx.run_until_parked();
    }
}

/// Jobs as a registry tells them, the first news first.
fn told(title: &str, run: impl FnOnce(&JobContext)) -> Vec<JobSnapshot> {
    #[derive(Default)]
    struct All(std::sync::Mutex<Vec<JobSnapshot>>);
    impl jobs::EventSink for All {
        fn emit(&self, job: &JobSnapshot) {
            self.0.lock().unwrap().push(job.clone());
        }
    }
    let all = Arc::new(All::default());
    let job = JobRegistry::with_clock(all.clone(), Arc::new(FakeClock::at_wall_ms(0)), 0).register("copy", title, None);
    job.reporter().start();
    run(&job);
    drop(job);
    std::mem::take(&mut all.0.lock().unwrap())
}

#[gpui::test]
fn no_answer_is_not_an_empty_list(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx)).with_list();
    let page = seen.page.clone();
    assert!(page.shows("jobs-waiting") && !page.shows("jobs-empty"));
    agent.lists(Err("The agent does not answer."), &seen);
    assert!(page.shows("jobs-missing") && !page.shows("jobs-empty"));
    assert!(page.shows("The jobs are not known") && !page.shows("No jobs"));
    page.click("jobs-ask");
    assert!(page.shows("jobs-waiting"));
    agent.lists(Err("The agent does not answer."), &seen);
    // News of a job says that somebody is there again: the list is asked for once.
    let news = told("Copy recordings", |_| {});
    seen.jobs(|jobs, cx| jobs.hear(news, cx));
    assert!(page.shows("job-row-1"));
    assert_eq!(agent.lists.borrow().len(), 1);
    let mut other = told("Copy reports", |_| {}).pop().unwrap();
    other.id = JobId(2);
    agent.lists(Ok(vec![other]), &seen);
    assert!(page.shows("job-row-1") && page.shows("job-row-2") && !page.shows("jobs-missing"));
}

#[gpui::test]
fn a_page_that_waits_for_a_job_says_its_end_itself(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    agent.lists(Ok(vec![]), &seen);
    let ends = |title: &str, id| {
        let job = told(title, |job| drop(job.run(|_| Ok(())))).pop().unwrap();
        JobSnapshot { id: JobId(id), ..job }
    };
    agent.awaited.set(Some(JobId(1)));
    seen.jobs(|jobs, cx| jobs.hear([ends("Copy recordings", 1), ends("Copy reports", 2)], cx));
    assert!(!seen.page.shows("Copy recordings: done") && seen.page.shows("Copy reports: done"));
}

/// No window is in front here, as when the person works with another program: then an awaited job has a message, and this owner's still none.
#[gpui::test]
fn an_owner_with_messages_of_its_own_gets_none_from_the_kit(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    agent.lists(Ok(vec![]), &seen);
    VisualTestContext::from_window(seen.page.window(), &seen.cx).deactivate_window();
    seen.cx.run_until_parked();
    let mut fails = |title: &str, id| {
        let end: Result<(), _> = Err(JobError::Failed("The disk is full.".into()));
        let job = told(title, |job| drop(job.run(|_| end))).pop().unwrap();
        seen.jobs(|jobs, cx| jobs.hear([JobSnapshot { id: JobId(id), ..job }], cx));
        seen.page.shows(&format!("{title} failed"))
    };
    agent.awaited.set(Some(JobId(1)));
    assert!(fails("Copy recordings", 1), "control: awaited, but nobody looks");
    agent.posts.set(true);
    assert!(!fails("Copy reports", 2));
}

/// No window is in front here, as when the person works with another program: then an awaited job has a message, and this owner's still none.
#[gpui::test]
fn an_owner_with_messages_of_its_own_gets_none_from_the_kit__posts(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    agent.lists(Ok(vec![]), &seen);
    VisualTestContext::from_window(seen.page.window(), &seen.cx).deactivate_window();
    seen.cx.run_until_parked();
    let mut fails = |title: &str, id| {
        let end: Result<(), _> = Err(JobError::Failed("The disk is full.".into()));
        let job = told(title, |job| drop(job.run(|_| end))).pop().unwrap();
        seen.jobs(|jobs, cx| jobs.hear([JobSnapshot { id: JobId(id), ..job }], cx));
        seen.page.shows(&format!("{title} failed"))
    };
    agent.awaited.set(Some(JobId(1)));
    assert!(fails("Copy recordings", 1), "control: awaited, but nobody looks");
    agent.posts.set(true);
    assert!(!fails("Copy reports", 2));
}

#[gpui::test]
fn what_nobody_asked_for_is_told_only_when_it_failed(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    agent.lists(Ok(vec![]), &seen);
    let ends = |title: &str, id, end: Result<(), JobError>| {
        let job = told(title, |job| drop(job.run(|_| end))).pop().unwrap();
        JobSnapshot { id: JobId(id), ..job }
    };
    agent.own.set(Some(JobId(1)));
    let news = [ends("Tidy up", 1, Ok(())), ends("Copy reports", 2, Ok(()))];
    seen.jobs(|jobs, cx| jobs.hear(news, cx));
    assert!(!seen.page.shows("Tidy up: done") && seen.page.shows("Copy reports: done"));
    agent.own.set(Some(JobId(3)));
    let news = [ends("Tidy up", 3, Err(JobError::Failed("The disk is full.".into())))];
    seen.jobs(|jobs, cx| jobs.hear(news, cx));
    assert!(seen.page.shows("Tidy up failed"));
}

#[gpui::test]
fn a_cancel_that_did_not_arrive_can_be_pressed_again(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx)).with_list();
    agent.lists(Ok(told("Copy recordings", |_| {})), &seen);
    let page = seen.page.clone();
    page.click("job-cancel-1").click_off("job-cancel-1");
    seen.jobs(|jobs, cx| jobs.cancel(JobId(1), cx));
    assert_eq!(agent.cancels.borrow().len(), 1, "once is enough");
    let tell = agent.cancels.borrow_mut().remove(0);
    tell.send(Err("The agent went away.".into())).unwrap();
    seen.cx.run_until_parked();
    assert!(page.shows("The job could not be told to stop: The agent went away."));
    page.click("job-cancel-1");
    assert_eq!(agent.cancels.borrow().len(), 1);
}

#[gpui::test]
fn an_agent_that_began_anew_has_other_jobs(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx)).with_list();
    agent.lists(
        Ok(told("Copy recordings", |job| job.phase(Phase::items("copy", "Copying", 4)))),
        &seen,
    );
    // Its numbers begin at the start, so this is older news of the same job without that.
    seen.jobs(Jobs::begin_anew);
    assert!(!seen.page.shows("job-row-1") && !seen.page.shows("job-cancel-1"));
    let why = "The part of the program that did this work was started again meanwhile.";
    assert!(seen.page.shows(&format!("{why} It was last seen at: Copying, 0 of 4.")));
    let news = told("Copy reports", |_| {}).remove(0);
    assert!(matches!(news.state, JobState::Queued));
    agent.lists(Ok(vec![news]), &seen);
    assert!(seen.page.shows("Waiting for its turn"));
}

#[gpui::test]
fn only_the_newest_jobs_that_ended_are_kept(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx)).with_list();
    let runs = told("Copy recordings", |_| {}).pop().unwrap();
    let ended = told("Copy recordings", |job| drop(job.run(|_| Ok(())))).pop().unwrap();
    let mut all = vec![runs];
    all.extend((2..=60).map(|id| JobSnapshot {
        id: JobId(id),
        ..ended.clone()
    }));
    agent.lists(Ok(all), &seen);
    let page = &seen.page;
    assert!(page.shows("job-row-1"), "one that runs is never dropped");
    // 2 to 60 ended: the newest 50 are 11 to 60.
    let count = (1..=60).filter(|id| seen.page.bounds(&format!("job-row-{id}")).is_some()).count();
    assert_eq!(count, 51);
    assert!(page.bounds("job-row-10").is_none() && page.bounds("job-row-11").is_some());
    let top = |id: u32| page.bounds(&format!("job-row-{id}")).unwrap().top();
    assert!(top(1) < top(60) && top(60) < top(59), "what ended last is above the others");
}

#[gpui::test]
fn a_job_that_ended_before_the_list_came_is_no_news(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    let end = told("Copy recordings", |job| drop(job.run(|_| Ok(())))).pop().unwrap();
    agent.lists(Ok(vec![end.clone()]), &seen);
    assert!(!seen.page.shows("Copy recordings: done"));
    // The same news once more, and late.
    seen.jobs(|jobs, cx| jobs.hear([end], cx));
    assert!(!seen.page.shows("Copy recordings: done"));
}

#[gpui::test]
fn two_jobs_with_one_number_are_two_messages(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    agent.lists(Ok(vec![]), &seen);
    let news = told("Copy recordings", |job| drop(job.run(|_| Ok(()))));
    seen.jobs(|jobs, cx| jobs.hear(news, cx));
    assert!(seen.page.shows("Copy recordings: done"), "precondition");
    seen.jobs(Jobs::begin_anew);
    agent.lists(Ok(vec![]), &seen);
    let news = told("Copy reports", |job| drop(job.run(|_| Ok(()))));
    seen.jobs(|jobs, cx| jobs.hear(news, cx));
    assert!(seen.page.shows("Copy reports: done"), "precondition 2");
    assert!(seen.page.shows("Copy recordings: done"), "the first message is gone");
}

#[gpui::test]
fn escape_after_the_button_in_the_panel_is_gone(cx: &mut TestAppContext) {
    let app = Here::new(cx);
    let page = &app.seen.page;
    let job = app.begin("Copy recordings");
    app.told();
    page.click("jobs-status").press("tab enter");
    assert!(job.check().is_err(), "precondition, Cancel by the keyboard");
    drop(job.run(|job| job.check()));
    app.told();
    assert!(!page.shows("job-cancel-1") && page.shows("jobs-status-panel"), "precondition");
    page.press("escape");
    assert!(!page.shows("jobs-status-panel"), "Esc does nothing");
}

#[gpui::test]
fn escape_on_the_button_closes_the_panel(cx: &mut TestAppContext) {
    let app = Here::new(cx);
    let page = &app.seen.page;
    page.click("jobs-status").press("shift-tab");
    assert!(page.shows("jobs-status-panel"), "the button is a part of it");
    page.press("escape");
    assert!(!page.shows("jobs-status-panel"));
}

#[gpui::test]
fn a_job_that_its_owner_no_longer_knows_has_an_end_that_is_not_known(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    let mut at_work = told("Copy recordings", |_| {});
    at_work.truncate(2);
    agent.lists(Ok(at_work), &seen);
    let page = seen.page.clone();
    // The agent went away for a while. Meanwhile the job ended, and the agent forgot it.
    seen.jobs(Jobs::ask);
    agent.lists(Err("The agent does not answer."), &seen);
    page.click("jobs-status");
    assert!(page.shows("job-cancel-1"), "no answer ends nothing");
    page.press("escape");
    seen.jobs(Jobs::ask);
    agent.lists(Ok(vec![]), &seen);
    assert!(page.shows("Copy recordings: it is not known how it ended"));
    // Its time stands still.
    let drawn = seen.drawn.get();
    seen.after_seconds(4);
    assert_eq!(seen.drawn.get(), drawn);
    page.click("jobs-status");
    let why = "The part of the program that did this work answers, and doesn't know the job any more.";
    assert!(page.shows("Not known how it ended") && page.shows(why) && !page.shows("job-cancel-1"));
    // It is heard of after all.
    let end = told("Copy recordings", |job| drop(job.run(|_| Ok(())))).pop().unwrap();
    seen.jobs(|jobs, cx| jobs.hear([end], cx));
    assert!(page.shows("job-row-1") && !page.shows("Not known how it ended"));
}

#[gpui::test]
fn a_list_ends_no_job_that_was_heard_of_after_it_was_asked_for(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx)).with_list();
    let news = told("Copy recordings", |_| {});
    let (begins, goes_on) = (news[0].clone(), news[1].clone());
    let other = JobSnapshot {
        id: JobId(2),
        ..begins.clone()
    };
    seen.jobs(|jobs, cx| jobs.hear([begins], cx));
    agent.lists(Err("The agent does not answer."), &seen);
    seen.jobs(Jobs::ask);
    seen.jobs(|jobs, cx| jobs.hear([goes_on, other], cx));
    agent.lists.borrow_mut().drain(1..);
    agent.lists(Ok(vec![]), &seen);
    assert!(seen.page.shows("job-cancel-1") && seen.page.shows("job-cancel-2"));
}

#[gpui::test]
fn an_end_while_the_owner_was_away_is_told(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    let mut all = told("Copy recordings", |job| {
        drop(job.run(|_| Err::<(), _>(JobError::Failed("The disk is full.".into()))))
    });
    let end = all.pop().unwrap();
    agent.lists(Ok(all), &seen);
    seen.jobs(Jobs::ask);
    agent.lists(Err("The agent does not answer."), &seen);
    // One that nobody had heard of began and ended meanwhile too.
    let mut other = told("Copy reports", |job| drop(job.run(|_| Ok(())))).pop().unwrap();
    other.id = JobId(2);
    seen.jobs(Jobs::ask);
    agent.lists(Ok(vec![end.clone(), other.clone()]), &seen);
    assert!(seen.page.shows("Copy recordings failed") && seen.page.shows("Copy reports: done"));
    // Once: the next list holds them still.
    seen.jobs(Jobs::ask);
    agent.lists(Ok(vec![end, other]), &seen);
    assert!(
        seen.page.shows("Copy recordings failed") && seen.page.shows("Copy reports: done"),
        "not (×2)"
    );
    // The agent began anew in the middle of a job. What it does then is news from its first list on.
    let mut runs = told("Copy notes", |_| {}).pop().unwrap();
    runs.id = JobId(3);
    seen.jobs(|jobs, cx| jobs.hear([runs], cx));
    seen.jobs(Jobs::begin_anew);
    assert!(seen.page.shows("Copy notes: it is not known how it ended"));
    let done = told("Copy music", |job| drop(job.run(|_| Ok(())))).pop().unwrap();
    agent.lists(Ok(vec![done]), &seen);
    assert!(seen.page.shows("Copy music: done"));
}

#[gpui::test]
fn an_end_that_was_told_long_ago_is_not_told_again(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let owner = agent.clone();
    let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
    agent.lists(Ok(vec![]), &seen);
    // More than the program keeps. The agent still lists the first.
    let all = (1..=60).map(|id| JobSnapshot {
        id: JobId(id),
        ..told(&format!("Copy {id}"), |job| drop(job.run(|_| Ok(())))).pop().unwrap()
    });
    let all: Vec<_> = all.collect();
    seen.jobs(|jobs, cx| jobs.hear(all.clone(), cx));
    seen.jobs(Jobs::ask);
    agent.lists(Ok(all), &seen);
    assert!(seen.page.shows("Copy 60: done"));
    for again in ["Copy 1: done", "Copy 1: done (×2)"] {
        assert!(!seen.page.shows(again), "{again}");
    }
}

/// What the program hears after an outage, in which job 1 ended, and job 2 began and ended.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hears {
    /// The list with both.
    List,
    /// The end of job 1.
    First,
    /// Job 2 at work, then its end.
    Later,
}

#[gpui::test]
fn every_end_is_told_once_in_whatever_order_it_is_heard_of(cx: &mut TestAppContext) {
    use Hears::{First, Later, List};
    let orders: [&[Hears]; 14] = [
        &[List],
        &[List, List],
        &[First, List],
        &[Later, List],
        &[List, First],
        &[List, Later],
        &[First, Later],
        &[Later, First],
        &[First, Later, List],
        &[First, List, Later],
        &[Later, First, List],
        &[Later, List, First],
        &[List, First, Later],
        &[List, Later, First],
    ];
    for order in orders {
        // Whether the program knew job 1 before the outage, and whether it had a list by then.
        for (knew, listed) in [(true, true), (false, true), (true, false)] {
            let agent = Agent::default();
            let owner = agent.clone();
            let mut seen = Seen::new(cx, move |cx| Jobs::new(owner, [], cx));
            let mut first = told("Copy recordings", |job| drop(job.run(|_| Ok(()))));
            let first_ended = first.pop().unwrap();
            let mut later = told("Copy reports", |job| drop(job.run(|_| Ok(()))));
            later.iter_mut().for_each(|job| job.id = JobId(2));
            let later_ended = later.last().unwrap().clone();
            if listed {
                agent.lists(Ok(if knew { first } else { vec![] }), &seen);
            } else {
                seen.jobs(|jobs, cx| jobs.hear(first, cx));
            }
            // The outage.
            if listed {
                seen.jobs(Jobs::ask);
            }
            agent.lists(Err("The agent does not answer."), &seen);
            for hears in order.iter().chain([&List]) {
                match hears {
                    First => seen.jobs(|jobs, cx| jobs.hear([first_ended.clone()], cx)),
                    Later => seen.jobs(|jobs, cx| jobs.hear(later.clone(), cx)),
                    List => {
                        // News after an outage ask themselves.
                        if agent.lists.borrow().is_empty() {
                            seen.jobs(Jobs::ask);
                        }
                        agent.lists(Ok(vec![first_ended.clone(), later_ended.clone()]), &seen);
                    }
                }
            }
            for title in ["Copy recordings: done", "Copy reports: done"] {
                // One that is told twice has (×2) in its title.
                assert!(
                    seen.page.shows(title),
                    "{title} after {order:?}, knew it: {knew}, had a list: {listed}"
                );
            }
            seen.page.vanish();
        }
    }
}

/// Whether it still runs, is unheard of, or how it ended: a page that reads the result must not take one for the other.
#[gpui::test]
fn a_page_learns_how_its_job_ended(cx: &mut TestAppContext) {
    let mut here = Here::new(cx);
    let of = |here: &mut Here, id| {
        here.seen
            .change(|main, cx| main.one = Some(cx.new(|cx| One::new(&main.jobs, id, cx))));
        let main = here.seen.main.upgrade().unwrap();
        here.seen.cx.read(|cx| main.read(cx).one.as_ref().unwrap().read(cx).ended(cx))
    };
    assert_eq!(of(&mut here, JobId(99)), None);
    let [copied, refused, stopped] = ["Copy photos", "Copy films", "Copy music"].map(|title| here.begin(title));
    let ids = [copied.id(), refused.id(), stopped.id()];
    for id in ids {
        assert_eq!(of(&mut here, id), None);
    }
    copied.run(|_| Ok(())).unwrap();
    assert!(refused.run(|_| Err::<(), _>(JobError::Failed("The disk is full.".into()))).is_err());
    JobRegistry::cancel(&here.registry, ids[2]);
    assert!(stopped.run(|job| job.check()).is_err());
    here.told();
    let ended = ids.map(|id| of(&mut here, id));
    let wanted = [Ended::Done, Ended::Failed("The disk is full.".into()), Ended::Cancelled];
    assert_eq!(ended, wanted.map(Some));

    let left = here.begin("Copy letters");
    let one = left.id();
    assert_eq!(of(&mut here, one), None);
    here.seen.jobs(Jobs::begin_anew);
    let main = here.seen.main.upgrade().unwrap();
    let ended = here.seen.cx.read(|cx| main.read(cx).one.as_ref().unwrap().read(cx).ended(cx));
    assert!(matches!(ended, Some(Ended::Unknown(_))), "{ended:?}");
}

/// A job with this number: still at work, or as it ended.
fn one(id: u64, title: &str, end: Option<Result<(), JobError>>) -> JobSnapshot {
    let ends = end.is_some();
    let mut all = match end {
        Some(end) => told(title, |job| drop(job.run(|_| end))),
        None => told(title, |_| {}),
    };
    if all.last().is_some_and(|job| job.state.is_terminal()) && !ends {
        all.pop();
    }
    JobSnapshot {
        id: JobId(id),
        ..all.pop().unwrap()
    }
}

fn failed() -> Result<(), JobError> {
    Err(JobError::Failed("The disk is full.".into()))
}

fn rows(page: &Page) -> Vec<u64> {
    (1..=9).filter(|id| page.bounds(&format!("job-row-{id}")).is_some()).collect()
}

/// A program whose jobs another one runs, with a list in its window.
fn with_agent(cx: &TestAppContext, agent: &Agent, kinds: Vec<Kind>) -> Seen {
    let owner = agent.clone();
    Seen::new(cx, move |cx| Jobs::new(owner, kinds, cx))
}

#[gpui::test]
fn each_window_lists_its_own_jobs_and_those_of_the_program(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let mut seen = with_agent(cx, &agent, vec![]).with_list();
    let (page, second) = (seen.page.clone(), seen.second());
    for (id, window) in [(1, "main"), (2, "second")] {
        let window = Some(seen.opening(window));
        agent.about.borrow_mut().insert(
            JobId(id),
            About {
                window,
                ..About::default()
            },
        );
    }
    agent.lists(Ok([1, 2, 3].map(|id| one(id, &format!("Copy {id}"), None)).into()), &seen);
    assert_eq!((rows(&page), rows(&second)), (vec![1, 3], vec![2, 3]));
    assert!(page.shows("All (2)") && page.shows("Active (2)"));
    // The end is told where the job belongs.
    let ends = [1, 2].map(|id| JobSnapshot {
        seq: 9,
        ..one(id, &format!("Copy {id}"), Some(Ok(())))
    });
    seen.change(|main, _| main.list = None);
    seen.jobs(|jobs, cx| jobs.hear(ends, cx));
    assert!(page.shows("Copy 1: done") && !page.shows("Copy 2: done"));
    assert!(second.shows("Copy 2: done") && !second.shows("Copy 1: done"));
}

#[gpui::test]
fn a_window_that_goes_takes_its_ended_jobs_and_leaves_what_is_at_work(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let seen = with_agent(cx, &agent, vec![]).with_list();
    let second = seen.second();
    let about = About {
        window: Some(seen.opening("second")),
        ..About::default()
    };
    agent.about.borrow_mut().extend([1, 2].map(|id| (JobId(id), about)));
    agent.lists(
        Ok(vec![one(1, "Copy recordings", None), one(2, "Copy reports", Some(Ok(())))]),
        &seen,
    );
    assert_eq!((rows(&seen.page), rows(&second)), (vec![], vec![1, 2]));
    let cx = seen.cx.clone();
    cx.update(|cx| windows::close("second", cx));
    cx.run_until_parked();
    assert_eq!(rows(&seen.page), [1]);
    // The next window with that name inherits nothing.
    assert_eq!(rows(&seen.second()), [1]);
}

#[gpui::test]
fn a_job_of_a_window_that_has_gone_is_the_programs_while_it_is_at_work(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let seen = with_agent(cx, &agent, vec![]).with_list();
    drop(seen.second());
    let about = About {
        window: Some(seen.opening("second")),
        ..About::default()
    };
    agent.about.borrow_mut().extend([1, 2].map(|id| (JobId(id), about)));
    seen.cx.clone().update(|cx| windows::close("second", cx));
    agent.lists(
        Ok(vec![one(1, "Copy recordings", None), one(2, "Copy reports", Some(Ok(())))]),
        &seen,
    );
    assert_eq!(rows(&seen.page), [1]);
}

#[gpui::test]
fn what_an_earlier_run_did_is_seen_and_cleared_without_the_owner(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let act = Act::simple(|_, _| {});
    let result = act.clone();
    let copy = Kind::new("copy", "Copy")
        .result(move |_| Some(result.clone()))
        .source(move |_| Some(("event 42".into(), act.clone())));
    let mut seen = with_agent(cx, &agent, vec![copy]).with_list();
    let about = About {
        unseen: true,
        ..About::default()
    };
    agent.about.borrow_mut().insert(JobId(1), about);
    agent.lists(Ok(vec![one(1, "Copy recordings", Some(Ok(())))]), &seen);
    let offers = ["Show result", "Started from: event 42"];
    assert!(offers.iter().all(|words| seen.page.shows(words)));
    seen.jobs(Jobs::begin_anew);
    assert!(
        !offers.iter().any(|words| seen.page.shows(words)),
        "its number belongs to another job soon"
    );
    agent.lists(Ok(vec![one(1, "Copy reports", None)]), &seen);
    seen.change(|main, _| main.list = None);
    assert_eq!(*agent.saw.borrow(), []);
    let mut seen = seen.with_list();
    let page = seen.page.clone();
    assert!(page.shows("Running (1)") && page.shows("Finished (1)"));
    page.click("jobs-clear");
    assert!(page.shows("Running (1)") && !page.shows("Finished (1)"));
    assert_eq!(*agent.forgot.borrow(), [], "its number belongs to another job now");
    let end = JobSnapshot {
        seq: 9,
        ..one(1, "Copy reports", Some(Ok(())))
    };
    seen.jobs(|jobs, cx| jobs.hear([end], cx));
    assert!(page.shows("Finished (1)"));
}

#[gpui::test]
fn what_was_cut_off_before_the_owner_began_anew_is_no_news(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let mut seen = with_agent(cx, &agent, vec![]);
    agent.lists(Ok(vec![]), &seen);
    seen.jobs(Jobs::begin_anew);
    let about = About {
        cut_off: true,
        ..About::default()
    };
    agent.about.borrow_mut().insert(JobId(1), about);
    let all = vec![one(1, "Copy recordings", None), one(2, "Copy reports", Some(failed()))];
    agent.lists(Ok(all), &seen);
    assert!(seen.page.shows("Copy reports failed"));
    assert!(!seen.page.shows("Copy recordings: it is not known how it ended"));
}

#[gpui::test]
fn a_job_that_the_last_end_cut_off_says_so_and_begins_again(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let about = About {
        cut_off: true,
        unseen: true,
        ..About::default()
    };
    // The second was there at the last start already, and the person saw it then.
    let seen_before = About { unseen: false, ..about };
    agent.about.borrow_mut().extend([(JobId(1), about), (JobId(2), seen_before)]);
    let began = Rc::<RefCell<Vec<Option<Opening>>>>::default();
    let begins = began.clone();
    let again = Act::new(move |window, _| {
        begins.borrow_mut().push(window);
        Task::ready(Err("The folder is gone.".into()))
    });
    let copy = Kind::new("copy", "Copy").again(move |_| Some(again.clone()));
    let seen = with_agent(cx, &agent, vec![copy]).with_list();
    agent.lists(Ok(vec![one(1, "Copy recordings", None), one(2, "Copy reports", None)]), &seen);
    let page = &seen.page;
    assert!(!page.shows("job-new-2") && page.shows("job-again-2"));
    assert!(page.shows("Interrupted") && page.shows("job-new-1") && !page.shows("job-cancel-1"));
    assert!(!page.shows("Copy recordings: it is not known how it ended"), "it is no news");
    page.click("job-again-1");
    assert_eq!(*began.borrow(), [Some(seen.opening("main"))]);
    assert!(page.shows("The folder is gone."));
}

/// A program does this with its buttons: it shows the new job, and goes to a page that lists all.
#[gpui::test]
fn a_button_of_a_job_may_show_another_job_and_the_list(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let main = Rc::<RefCell<WeakEntity<Main>>>::new(RefCell::new(WeakEntity::new_invalid()));
    let to = main.clone();
    let act = Act::simple(move |_, cx| {
        let main = to.borrow().upgrade().unwrap();
        main.update(cx, |main, cx| {
            main.jobs.update(cx, |jobs, cx| jobs.hear([one(4, "Copy films", None)], cx));
            main.one = Some(cx.new(|cx| One::new(&main.jobs, JobId(4), cx)));
            main.list = Some(cx.new(|cx| List::new(&main.jobs, cx)));
            cx.notify();
        });
    });
    let [again, result, source] = [0, 1, 2].map(|_| act.clone());
    let copy = Kind::new("copy", "Copy")
        .again(move |_| Some(again.clone()))
        .result(move |_| Some(result.clone()))
        .source(move |_| Some(("event 42".into(), source.clone())));
    let mut seen = with_agent(cx, &agent, vec![copy]).with_list();
    *main.borrow_mut() = seen.main.clone();
    let all = vec![one(1, "Copy recordings", Some(failed())), one(2, "Copy reports", Some(Ok(())))];
    agent.lists(Ok(all), &seen);
    let page = seen.page.clone();
    for button in ["job-again-1", "job-result-2", "job-source-1"] {
        seen.change(|main, _| main.one = None);
        page.click(button);
        let shows_one = seen.cx.read(|cx| seen.main.upgrade().unwrap().read(cx).one.is_some());
        assert!(shows_one && page.shows("job-row-4"), "{button}");
    }
}

#[gpui::test]
fn the_reason_of_a_button_goes_when_the_job_goes_on(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let source = Act::new(|_, _| Task::ready(Err("The event is gone.".into())));
    let copy = Kind::new("copy", "Copy").source(move |_| Some(("event 42".into(), source.clone())));
    let mut seen = with_agent(cx, &agent, vec![copy]).with_list();
    agent.lists(Ok(vec![one(1, "Copy recordings", None)]), &seen);
    let page = seen.page.clone();
    page.click("job-source-1");
    assert!(page.shows("The event is gone."));
    let news = |seq, end| JobSnapshot {
        seq,
        ..one(1, "Copy recordings", end)
    };
    seen.jobs(|jobs, cx| jobs.hear([news(8, None)], cx));
    assert!(page.shows("The event is gone."), "it is where it was");
    seen.jobs(|jobs, cx| jobs.hear([news(9, Some(Ok(())))], cx));
    assert!(page.shows("job-row-1") && !page.shows("The event is gone."));
}

#[gpui::test]
fn only_a_job_that_is_done_shows_its_result_and_each_leads_to_where_it_began(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let pressed = Rc::<RefCell<Vec<&str>>>::default();
    let act = |what: &'static str| {
        let pressed = pressed.clone();
        Act::simple(move |_, _| pressed.borrow_mut().push(what))
    };
    let (result, source) = (act("result"), act("source"));
    let copy = Kind::new("copy", "Copy")
        .result(move |_| Some(result.clone()))
        .source(move |job| (job.id == JobId(2)).then(|| ("event 42".into(), source.clone())));
    let seen = with_agent(cx, &agent, vec![copy]).with_list();
    let all = vec![
        one(1, "Copy recordings", None),
        one(2, "Copy reports", Some(Ok(()))),
        one(3, "Copy notes", Some(failed())),
    ];
    agent.lists(Ok(all), &seen);
    let page = &seen.page;
    assert_eq!([1, 2, 3].map(|id| page.shows(&format!("job-result-{id}"))), [false, true, false]);
    assert_eq!([1, 2, 3].map(|id| page.shows(&format!("job-source-{id}"))), [false, true, false]);
    page.click("job-result-2").click("job-source-2");
    assert_eq!(*pressed.borrow(), ["result", "source"]);
}

#[gpui::test]
fn what_the_person_cleared_stays_away_unless_the_owner_could_not_forget_it(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let mut seen = with_agent(cx, &agent, vec![]).with_list();
    let all = || {
        vec![
            one(1, "Copy recordings", None),
            one(2, "Copy reports", Some(Ok(()))),
            one(3, "Copy notes", Some(failed())),
        ]
    };
    agent.lists(Ok(all()), &seen);
    let (page, second) = (seen.page.clone(), seen.second());
    page.click("jobs-clear");
    assert_eq!(rows(&page), [1], "what is at work stays");
    agent.forgot.borrow_mut().sort();
    assert_eq!(*agent.forgot.borrow(), [JobId(2), JobId(3)]);
    // A list that was under way then.
    seen.jobs(Jobs::ask);
    agent.lists(Ok(all()), &seen);
    assert_eq!(rows(&page), [1]);
    let tell = agent.forgets.borrow_mut().remove(0);
    tell.send(Err("The agent went away.".into())).unwrap();
    seen.cx.run_until_parked();
    assert_eq!(rows(&page), [1, 2, 3]);
    let why = "The jobs could not be cleared: The agent went away.";
    assert!(page.shows(why) && !second.shows(why) && second.shows("job-row-3"));
    seen.change(|main, _| main.list = None);
    assert!(!seen.with_list().page.shows(why), "the person has read it");
}

#[gpui::test]
fn a_choice_hides_the_others_and_clears_only_what_it_shows(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let mut seen = with_agent(cx, &agent, vec![]).with_list();
    let all = vec![
        one(1, "Copy recordings", None),
        one(2, "Copy reports", Some(Ok(()))),
        one(3, "Copy notes", Some(failed())),
    ];
    agent.lists(Ok(all), &seen);
    let page = seen.page.clone();
    assert!(page.shows("Running (1)") && page.shows("Finished (2)"), "the groups");
    page.click("jobs-failed");
    assert_eq!(rows(&page), [3]);
    // Nobody sees this one end.
    let end = JobSnapshot {
        seq: 9,
        ..one(1, "Copy recordings", Some(Ok(())))
    };
    seen.jobs(|jobs, cx| jobs.hear([end], cx));
    assert!(page.shows("Copy recordings: done"));
    page.click("jobs-clear");
    assert!(page.shows("jobs-none") && !page.shows("jobs-empty"));
    assert_eq!(*agent.forgot.borrow(), [JobId(3)]);
    page.click("jobs-all");
    assert_eq!(rows(&page), [1, 2]);
    page.click("jobs-kind").click("jobs-kind-copy");
    assert_eq!(rows(&page), [1, 2]);
}

#[gpui::test]
fn an_end_that_nobody_saw_is_marked_until_the_person_leaves_the_list(cx: &mut TestAppContext) {
    let agent = Agent::default();
    let mut seen = with_agent(cx, &agent, vec![]);
    agent.lists(Ok(vec![]), &seen);
    seen.jobs(|jobs, cx| jobs.hear([one(1, "Copy recordings", Some(Ok(())))], cx));
    let page = seen.page.clone();
    let mut seen = seen.with_list();
    assert!(page.shows("job-new-1"));
    // One that ends before the eyes of the person is not marked.
    seen.jobs(|jobs, cx| jobs.hear([one(2, "Copy reports", Some(Ok(())))], cx));
    assert!(page.shows("job-new-1") && !page.shows("job-new-2"));
    assert_eq!(*agent.saw.borrow(), []);
    // They still saw it when a choice hides it at the end.
    page.click("jobs-failed");
    assert!(!page.shows("job-row-1"));
    seen.change(|main, _| main.list = None);
    assert_eq!(*agent.saw.borrow(), [JobId(1)]);
    assert!(!seen.with_list().page.shows("job-new-1"));
}

#[gpui::test]
fn the_person_moves_a_job_that_waits(cx: &mut TestAppContext) {
    let agent = Agent::default();
    agent.line.borrow_mut().extend([JobId(3), JobId(2)]);
    let seen = with_agent(cx, &agent, vec![]).with_list();
    let waits = |id| JobSnapshot {
        state: JobState::Queued,
        ..one(id, "Summary", None)
    };
    agent.lists(Ok(vec![one(1, "Copy recordings", None), waits(2), waits(3)]), &seen);
    let page = &seen.page;
    let order = || {
        let mut all = rows(page);
        all.sort_by_key(|id| page.bounds(&format!("job-row-{id}")).unwrap().top());
        all
    };
    assert_eq!(order(), [1, 3, 2]);
    assert!(page.shows("Waiting for its turn, 1 of 2") && !page.shows("job-sooner-1"));
    page.click_off("job-sooner-3").click_off("job-later-2");
    page.click("job-sooner-2");
    assert_eq!(order(), [1, 2, 3]);
}
