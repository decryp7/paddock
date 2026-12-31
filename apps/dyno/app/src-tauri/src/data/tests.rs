use super::*;
use crate::app::tests::Stage;
use crate::testrig::{alert, live};
use dyno_core::protocol::Overhead;
use dyno_platform::fake::SampleHold;
use gpui::test_support::Page;
use gpui::{div, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, WindowOptions};
use paddock_desktop::windows;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::channel;

/// A page that watches no readings.
const QUIET: &str = "why-slow";

/// A page with one value.
struct Probe(Live<f32>);

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = |used: &f32| {
            let name = format!("used-{used}");
            div().debug_selector(move || name.clone()).child("value")
        };
        div().size_full().child(self.0.draw("used", draw, cx))
    }
}

/// Opens it beside the main window, whose own page watches nothing any more.
fn probe(stage: &Stage) -> Page {
    stage.main().click(QUIET);
    let shown = stage.cx.update(|cx| {
        windows::show("probe", WindowOptions::default(), cx, |_, cx| {
            cx.new(|cx| {
                Probe(Live::new(
                    LiveDetail::Summary,
                    cx,
                    |page: &mut Probe| &mut page.0,
                    // The stand-in agent never finds itself among the processes.
                    |u| Some(u.overhead.agent_cpu().unwrap_or(0.0)),
                    |_, _| {},
                ))
            })
        })
    });
    drop(shown);
    stage.window("probe")
}

/// The agent stays connected, and none of its readings comes any more. Those of the test do.
pub(crate) fn shut(stage: &Stage) {
    *stage.shell().shut.lock().unwrap() = true;
    stage.cx.run_until_parked();
}

/// The agent stays connected and measures nothing more.
pub(super) fn silence(stage: &Stage) -> SampleHold {
    let hold = stage.agent.fake.hold_samples();
    assert!(hold.wait_parked(paddock_testkit::HANG_GUARD), "the agent waits for the sensors");
    // The last measurement may still be on its way to the windows.
    stage.until("the last reading has come", || {
        *stage.newest.lock().unwrap() == stage.agent.fake.with(|f| f.last_sample.as_ref().map(|s| s.at))
    });
    stage.cx.run_until_parked();
    hold
}

/// See [`Link::catches_jobs`].
pub(crate) fn catch_jobs(stage: &Stage) -> Vec<dyno_core::jobs::JobSpec> {
    stage.cx.run_until_parked();
    stage.cx.update(|cx| link(cx).clone().update(cx, |link, _| link.catches_jobs()))
}

/// News of the agent. What the shell judges goes through it, as the agent's own does.
pub(crate) fn tell(stage: &Stage, push: Push) {
    use crate::link::Sink;
    match push {
        Push::Live(update) => stage.shell().reads(*update),
        Push::Agent(status) => stage.shell().agent(status),
        push => stage.cx.read(|cx| link(cx).read(cx).front()).tell(push),
    }
    stage.cx.run_until_parked();
}

/// A reading of an agent that measures this often.
fn reading(used: f32, every: Duration) -> Push {
    let update = live(used);
    let overhead = Overhead {
        sampling_interval_ms: every.as_millis() as u32,
        ..update.overhead
    };
    Push::Live(Box::new(LiveUpdate { overhead, ..update }))
}

fn pass(stage: &Stage, seconds: u64) {
    for _ in 0..seconds {
        stage.cx.executor().advance_clock(LOOKS);
        stage.cx.run_until_parked();
    }
}

/// What the pages hear of one kind from now on.
fn hears<K: Clone + 'static>(stage: &Stage) -> Rc<RefCell<Vec<K>>>
where
    News: EventEmitter<K>,
{
    let heard: Rc<RefCell<Vec<K>>> = Rc::default();
    let keeps = heard.clone();
    stage.cx.update(|cx| {
        let news = link(cx).read(cx).news.clone();
        cx.subscribe(&news, move |_, news: &K, _| keeps.borrow_mut().push(news.clone()))
            .detach();
    });
    heard
}

#[gpui::test]
fn a_page_hears_only_what_it_asked_for(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (alerts, wakes) = (hears::<Answer<Alert>>(&stage), hears::<Answer<WakesView>>(&stage));
    tell(&stage, Push::Alert(Box::new(alert("full"))));
    tell(&stage, Push::WidgetLayout(DynoSurface::Dashboard));
    assert!(alerts
        .borrow()
        .iter()
        .any(|a| Outcome(a.clone()).into_result().unwrap().id == "full"));
    assert!(wakes.borrow().is_empty());
}

#[gpui::test]
fn a_full_bridge_has_everything_asked_for_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (alerts, missed) = (hears::<Answer<Alert>>(&stage), hears::<Anew>(&stage));
    let front = stage.cx.read(|cx| link(cx).read(cx).front());
    for at in 0..bridge::MOST + 3 {
        front.tell(Push::Alert(Box::new(alert(&at.to_string()))));
    }
    stage.cx.run_until_parked();
    assert_eq!(alerts.borrow().len(), bridge::MOST);
    assert_eq!(*missed.borrow(), [Anew { another: false }]);
}

#[gpui::test]
fn a_lost_connection_is_shown_and_comes_back(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = probe(&stage);
    stage.until("a value is there", || page.shows("used-0"));
    // Nothing new comes until the test says so, else the trouble could be over before it is seen.
    let hold = silence(&stage);
    stage.link().reconnect();
    stage.until("the page says why", || page.shows("used-reason"));
    assert!(page.shows("used-0"), "the last value stays");
    drop(hold);
    stage.until("a new value is there", || page.shows("used-0") && !page.shows("used-above"));
}

#[gpui::test]
fn an_open_link_without_news_is_shown_as_old_and_comes_back(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = probe(&stage);
    shut(&stage);
    tell(&stage, reading(7.0, LOOKS));
    pass(&stage, 5);
    assert!(page.shows("used-7") && !page.shows("used-above"));
    pass(&stage, 1);
    assert!(page.shows("used-7") && page.shows("used-reason"));
    assert!(stage.link().connected());
    tell(&stage, reading(8.0, LOOKS));
    assert!(page.shows("used-8") && !page.shows("used-above"));
}

/// Readings come, so the link is well, and only this page's value is not among them.
#[gpui::test]
fn a_value_that_stays_away_from_the_readings_is_shown_as_old(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().click(QUIET);
    shut(&stage);
    let shown = stage.cx.update(|cx| {
        windows::show("probe", WindowOptions::default(), cx, |_, cx| {
            cx.new(|cx| {
                let read = |u: &LiveUpdate| u.processes.as_ref().map(|all| all.len() as f32);
                Probe(Live::new(
                    LiveDetail::Processes,
                    cx,
                    |page: &mut Probe| &mut page.0,
                    read,
                    |_, _| {},
                ))
            })
        })
    });
    drop(shown);
    let page = stage.window("probe");
    // The processes are read every two seconds, the rest every second.
    let tells = |processes: Option<Vec<_>>| {
        let update = live(0.0);
        let overhead = Overhead {
            process_interval_ms: 2_000,
            ..update.overhead
        };
        tell(
            &stage,
            Push::Live(Box::new(LiveUpdate {
                overhead,
                processes,
                ..update
            })),
        );
    };
    let without = |seconds| {
        for _ in 0..seconds {
            pass(&stage, 1);
            tells(None);
        }
    };
    tells(None);
    without(10);
    assert!(page.shows("used-waiting"), "five times its interval is not over");
    without(1);
    assert!(page.shows("used-again") && !page.shows("used-waiting"));
    tells(Some(Vec::new()));
    assert!(page.shows("used-0") && !page.shows("used-above"));
    without(10);
    assert!(page.shows("used-0") && !page.shows("used-above"));
    without(1);
    assert!(page.shows("used-0") && page.shows("used-above") && page.shows("used-reason"));
}

#[gpui::test]
fn an_agent_that_sends_nothing_at_all_is_told(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    stage.main().click(QUIET);
    shut(&stage);
    let page = probe(&stage);
    assert!(page.shows("used-waiting"));
    // The settings' own interval counts until the agent names one.
    let interval = stage.shell().sampling_interval();
    pass(&stage, interval.as_secs() * 5 + 2);
    assert!(page.shows("used-again") && !page.shows("used-waiting"));
}

#[gpui::test]
fn a_slower_agent_is_not_taken_for_a_silent_one(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = probe(&stage);
    shut(&stage);
    // clock: data — the interval that the agent names
    tell(&stage, reading(7.0, Duration::from_secs(10)));
    pass(&stage, 50);
    assert!(page.shows("used-7") && !page.shows("used-above"));
    pass(&stage, 1);
    assert!(page.shows("used-above"));
}

/// The message's own time lies an hour ahead, as after the clock was set back.
#[gpui::test]
fn a_clock_that_was_set_back_makes_no_old_number_current(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = probe(&stage);
    shut(&stage);
    let mut update = live(7.0);
    update.system.at = dyno_core::time::Timestamp(jiff::Timestamp::now().as_millisecond() + 3_600_000);
    tell(&stage, Push::Live(Box::new(update)));
    pass(&stage, 6);
    assert!(page.shows("used-above"));
}

#[gpui::test]
fn try_again_on_a_silent_link_connects_anew_and_its_words_stay(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = probe(&stage);
    stage.until("a value is there", || page.shows("used-0"));
    let hold = silence(&stage);
    pass(&stage, stage.shell().sampling_interval().as_secs() * 5 + 2);
    assert!(page.shows("used-reason"));
    let before = stage.link().connection();
    page.click("used-again");
    assert!(page.shows("used-0") && page.shows("used-reason"), "until something comes");
    stage.until("a new connection is there", || {
        let now = stage.link().connection();
        now.is_some() && now != before
    });
    assert!(page.shows("used-0") && page.shows("used-reason"));
    drop(hold);
    stage.until("a new value is there", || page.shows("used-0") && !page.shows("used-above"));
}

/// The agent sends its newest reading again on each new connection.
#[gpui::test]
fn the_reading_from_before_a_trouble_does_not_end_it(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let page = probe(&stage);
    shut(&stage);
    let again = live(7.0);
    let tells = || tell(&stage, Push::Live(Box::new(again.clone())));
    tells();
    tells();
    assert!(page.shows("used-7") && !page.shows("used-above"));
    pass(&stage, 6);
    assert!(page.shows("used-reason"));
    tells();
    assert!(page.shows("used-7") && page.shows("used-reason"));
}

#[gpui::test]
fn closing_a_page_ends_what_it_watched(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let front = stage.cx.read(|cx| link(cx).read(cx).front());
    let before = stage.link().wanted_detail();
    assert!(front.window_open());
    stage.main().click(QUIET);
    stage.cx.run_until_parked();
    assert!(!front.window_open());
    let nothing = stage.link().wanted_detail();
    assert_ne!(nothing, before);
    let page = probe(&stage);
    assert!(front.window_open());
    assert_eq!(stage.link().wanted_detail(), LiveDetail::Summary);
    page.vanish();
    stage.cx.run_until_parked();
    assert!(!front.window_open());
    assert_eq!(stage.link().wanted_detail(), nothing);
}

/// Waits for it while the windows work.
pub(crate) fn answer<T: 'static>(stage: &Stage, asked: Task<T>) -> T {
    let told = Rc::new(RefCell::new(None));
    let keeps = told.clone();
    let waits = async move { *keeps.borrow_mut() = Some(asked.await) };
    stage.cx.foreground_executor().spawn(waits).detach();
    stage.until("there is an answer", || told.borrow().is_some());
    let answer = told.borrow_mut().take();
    answer.unwrap()
}

fn count(reply: Reply) -> Option<usize> {
    match reply {
        Reply::Jobs(jobs) => Some(jobs.len()),
        _ => None,
    }
}

#[gpui::test]
fn an_answer_of_another_kind_is_an_error_in_words(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    assert!(answer(&stage, stage.cx.read(|cx| act(Request::Jobs, count, cx)))
        .problem()
        .is_none());
    let other = answer(&stage, stage.cx.read(|cx| act(Request::Alerts { limit: 1 }, count, cx)));
    assert!(other.into_result().unwrap_err().message.contains("another kind"));
}

#[gpui::test]
fn a_folder_question_holds_no_other_work_up(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let (chosen, choice) = channel::<()>();
    let folder = stage.cx.read(|cx| beside(cx, move || Ok(choice.recv().is_ok())));
    // The person has not chosen yet.
    assert!(answer(&stage, stage.cx.read(|cx| act(Request::Jobs, count, cx)))
        .problem()
        .is_none());
    chosen.send(()).unwrap();
    assert!(answer(&stage, folder).unwrap());
}

#[gpui::test]
fn a_program_that_ends_answers_an_open_question(cx: &mut TestAppContext) {
    use crate::front::Desk;
    cx.executor().allow_parking();
    let desk = cx.update(|cx| crate::desk::Windows::start(|_| unreachable!("no window is asked for"), cx));
    let (tell, told) = channel();
    let asks = desk.clone();
    std::thread::spawn(move || tell.send(asks.pick_folder("Choose a folder")));
    paddock_testkit::wait::wait_until("the question is open", || {
        cx.run_until_parked();
        cx.did_prompt_for_paths()
    });
    cx.update(gpui::App::shutdown);
    assert_eq!(told.recv_timeout(paddock_testkit::HANG_GUARD).unwrap(), None);
    // What another thread wishes after the end is not done any more.
    desk.show_main();
    cx.run_until_parked();
}

/// "In 3 hours" and "Last known" change by themselves, although nothing comes.
#[gpui::test]
fn the_windows_are_drawn_again_without_news(cx: &mut TestAppContext) {
    struct Counts(Rc<RefCell<u32>>);
    impl Render for Counts {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            *self.0.borrow_mut() += 1;
            div()
        }
    }
    let stage = Stage::new(cx);
    let drawn = Rc::new(RefCell::new(0));
    let counts = drawn.clone();
    let show = move |cx: &mut App| windows::show("counts", WindowOptions::default(), cx, |_, cx| cx.new(|_| Counts(counts)));
    drop(stage.cx.update(show));
    stage.cx.run_until_parked();
    let before = *drawn.borrow();
    stage.cx.run_until_parked();
    assert_eq!(*drawn.borrow(), before, "nothing else draws it");
    stage.cx.executor().advance_clock(CLOCK);
    stage.cx.run_until_parked();
    assert!(*drawn.borrow() > before);
}
