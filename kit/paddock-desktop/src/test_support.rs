//! A whole program in memory, for the tests of its windows.
//!
//! [`Stage`] has what each program needs: the gate for what comes from other threads, the clock, the waits and the end. The program puts
//! itself on it and adds what is its own.

use crate::windows;
use gpui::test_support::{self, Page, news};
use gpui::theme::Look;
use gpui::{
    AppContext, BackgroundExecutor, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, WindowOptions, div,
};
use paddock_testkit::wait::{wait_for_seen, wait_until};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

/// Says where everything stood when a wait gave up: a start that hangs now and then is seen once in a thousand runs, and then this is all
/// there is (671).
struct Tells<'a>(&'a dyn Fn() -> String);

impl Drop for Tells<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", (self.0)());
        }
    }
}

/// The clock of the windows, which stands still until the test moves it: the program and its pages see the same time.
pub struct StageClock(BackgroundExecutor, Instant);

impl paddock_jobs::Clock for StageClock {
    fn monotonic(&self) -> Duration {
        // clock: data — the clock of the windows; it moves only with the test
        self.0.now().saturating_duration_since(self.1)
    }
    fn wall(&self) -> SystemTime {
        paddock_jobs::SystemClock.wall()
    }
    fn wait(&self, d: Duration, cancel: &paddock_jobs::CancelToken) -> Result<(), paddock_jobs::Cancelled> {
        paddock_jobs::SystemClock.wait(d, cancel)
    }
}

/// One part of a page in a window of its own. As in a program's windows it hears the mouse button, so nothing moves away under a press.
pub struct Alone<V>(pub Entity<V>);

impl<V: Render> Render for Alone<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(gpui::focus::base(window, cx)).child(self.0.clone())
    }
}

/// Where a program stands in a test: its windows are in memory, and what comes from other threads stops at a gate.
pub struct Stage {
    /// The program.
    pub cx: TestAppContext,
    /// Where everything stands, for a wait that gives up.
    says: Box<dyn Fn() -> String>,
}

impl Stage {
    /// An empty one. `says` tells where the program stands when a wait gives up: its log, and whom it waits for.
    pub fn new(cx: &TestAppContext, look: Look, says: impl Fn() -> String + 'static) -> Self {
        let cx = test_support::start(cx, look, |cx| cx.set_global(news::Gate::default()));
        // What a program asks runs on threads of its own.
        cx.executor().allow_parking();
        let says = Box::new(says);
        Self { cx, says }
    }

    /// The clock of the windows, for the parts of the program that want one.
    pub fn clock(&self) -> StageClock {
        let time = self.cx.executor();
        let now = time.now();
        StageClock(time, now)
    }

    /// Waits until this holds. It only looks, again and again; a click or a step of the clock in it is refused.
    ///
    /// Before you say that something does *not* happen, call [`Stage::rests`]: else what you want to rule out may still stand at the gate, and
    /// the check is green at every run.
    #[track_caller]
    pub fn until(&self, what: &str, holds: impl Fn() -> bool) {
        let _tells = Tells(&*self.says);
        wait_until(what, || news::looks(&self.cx, &holds));
    }

    /// Waits until this holds somewhere else. The windows stand still meanwhile, so no page asks too early.
    #[track_caller]
    pub fn until_elsewhere(&self, what: &str, holds: impl FnMut() -> bool) {
        let _tells = Tells(&*self.says);
        wait_until(what, holds);
    }

    /// Moves the clock by `each` until this holds, for something that a page looks at again and again.
    #[track_caller]
    pub fn until_later(&self, each: Duration, what: &str, holds: impl Fn() -> bool) {
        let _tells = Tells(&*self.says);
        wait_until(what, || {
            news::rests(&self.cx);
            let is_so = test_support::only_looks(&holds);
            if !is_so {
                news::later(&self.cx, each);
            }
            is_so
        });
    }

    /// Lets everything in and then lets so much time pass for the windows. What becomes due is on its way afterwards.
    #[track_caller]
    pub fn later(&self, time: Duration) {
        let _tells = Tells(&*self.says);
        news::later(&self.cx, time);
    }

    /// Lets everything in until nothing is on its way. For news that the test made up itself, and before it holds an answer back.
    #[track_caller]
    pub fn rests(&self) {
        let _tells = Tells(&*self.says);
        news::rests(&self.cx);
    }

    /// Acts while something is on its way, see [`news::meanwhile`].
    pub fn meanwhile<H: ?Sized, T>(&self, held: &H, acts: impl FnOnce() -> T) -> T {
        news::meanwhile(held, acts)
    }

    /// The person answers the system's question: `stage.chooses(|cx| cx.simulate_new_path_selection(|_| None))`.
    pub fn chooses(&self, answers: impl FnOnce(&TestAppContext)) {
        news::person_answers(&self.cx, answers);
    }

    /// The window of this name. Each one that a test looks at, so every dialog too, shows all its parts at the size that it has there.
    pub fn window(&self, name: &'static str) -> Page {
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get(name, cx));
        let page = Page::new(name, window.unwrap_or_else(|| panic!("the window {name:?} is open")), &self.cx);
        assert_eq!(page.cut_off(), Vec::<String>::new(), "of the window {name:?}");
        page
    }

    /// A part of a page in a window of its own, so that a test can reach into it.
    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    pub fn alone<V: Render>(
        &self,
        name: &'static str,
        make: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
    ) -> (Page, Entity<V>) {
        let made = Rc::new(RefCell::new(None));
        let keeps = made.clone();
        // One of this name that a test made before goes.
        self.cx.update(|cx| windows::close(name, cx));
        drop(self.cx.update(|cx| {
            windows::show(name, WindowOptions::default(), cx, move |window, cx| {
                let view = cx.new(|cx| make(window, cx));
                keeps.replace(Some(view.clone()));
                cx.new(|_| Alone(view))
            })
        }));
        let page = self.window(name);
        let view = made.take().expect("the window was built");
        (page, view)
    }

    /// The end of a test that went well, called when the program lets go of what its threads wait for. It waits for all that the test began.
    /// A program's own stage calls it in its `Drop`, when the test didn't fail; nothing calls it by itself.
    pub fn ends(&self) {
        // Of two things with one id a click could go to the wrong one when a list moves. This looks at all that the test has drawn.
        let same = self.cx.update(gpui::press::twins);
        assert_eq!(same, Vec::<String>::new(), "things to click with one id");
        let gate = self.cx.read(|cx| cx.global::<news::Gate>().clone());
        // An answer that comes when the program is gone would end the test. The end closes what a thread may still wait for.
        gate.opens();
        self.cx.quit();
        wait_for_seen("the end of what the test began on other threads", || {
            let runs = gate.runs();
            self.cx.run_until_parked();
            (runs.is_empty() && gate.runs().is_empty()).then_some(()).ok_or(runs)
        });
    }
}
