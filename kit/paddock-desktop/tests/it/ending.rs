//! What a program does as its last work, whichever way it ends.

use gpui::test_support::start;
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext, Context, IntoElement, Render, Result, Task, TestAppContext, Window};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::windows::{self, IfNot, LastWork};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

struct Main;

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Main")
    }
}

const LIMIT: Duration = Duration::from_secs(5);

/// What happened, in order.
#[derive(Clone, Default)]
struct Seen(Rc<RefCell<Vec<String>>>);

impl Seen {
    fn note(&self, what: impl Into<String>) {
        self.0.borrow_mut().push(what.into());
    }

    fn all(&self) -> Vec<String> {
        self.0.borrow_mut().drain(..).collect()
    }
}

/// A program with this last work.
fn program(cx: &TestAppContext, seen: &Seen, task: impl Fn(&mut App) -> Task<Result<()>> + 'static, stays: bool) -> TestAppContext {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let seen = seen.clone();
    cx.clone().update(|cx| {
        windows::before_end("the agent", cx, move |cx| {
            seen.note("work");
            let told = seen.clone();
            let tell = move |why: &dyn std::fmt::Display| told.note(format!("not ended: {why}"));
            LastWork {
                limit: LIMIT,
                task: task(cx),
                if_not: stays.then(|| Box::new(move |why, _: &mut App| tell(&why)) as IfNot),
            }
        });
    });
    cx
}

fn end(cx: &TestAppContext, seen: &Seen) {
    let seen = seen.clone();
    cx.clone().update(|cx| windows::end(cx, move |_| seen.note("end")));
    cx.run_until_parked();
}

#[gpui::test]
fn it_runs_without_a_window_and_ends_that_join_run_it_once(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let done = seen.clone();
    let task = move |cx: &mut App| {
        let done = done.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            done.note("done");
            Ok(())
        })
    };
    let cx = program(cx, &seen, task, false);
    end(&cx, &seen);
    end(&cx, &seen);
    assert_eq!(seen.all(), ["work"]);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(seen.all(), ["done", "end"]);
}

#[gpui::test]
fn one_that_fails_or_never_ends_holds_the_program_only_when_it_wants_to(cx: &mut TestAppContext) {
    let never = |cx: &mut App| cx.background_spawn(std::future::pending());
    let fails = |_: &mut App| Task::ready(Err(std::io::Error::other("it is busy").into()));
    for (stays, waits, why) in [
        (false, false, ""),
        (false, true, ""),
        (true, false, "not ended: it is busy"),
        (true, true, "not ended: it didn't end in time"),
    ] {
        let seen = Seen::default();
        let cx = if waits {
            program(cx, &seen, never, stays)
        } else {
            program(cx, &seen, fails, stays)
        };
        // The second time shows that one that stayed can be asked again.
        for _ in 0..2 {
            end(&cx, &seen);
            if waits {
                assert_eq!(seen.all(), ["work"]);
                cx.executor().advance_clock(LIMIT);
                cx.run_until_parked();
            } else {
                assert_eq!(seen.0.borrow_mut().remove(0), "work");
            }
            assert_eq!(seen.all(), [if stays { why } else { "end" }]);
        }
    }
}

#[gpui::test]
fn it_does_not_begin_while_a_window_wants_to_stay(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, |_| Task::ready(Ok(())), false);
    cx.clone().update(|cx| {
        drop(windows::show("main", window_options(), cx, |window, cx| {
            windows::before_close(window, cx, |_, _| Some(Task::ready(false)));
            cx.new(|_| Main)
        }));
    });
    cx.run_until_parked();
    end(&cx, &seen);
    assert_eq!(seen.all(), [""; 0]);
}

/// The Dock's "Quit", or the end of the session.
#[gpui::test]
fn it_runs_too_when_the_system_ends_the_program(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let (tell, told) = std::sync::mpsc::channel();
    let task = move |cx: &mut App| {
        let tell = tell.clone();
        cx.background_spawn(async move {
            tell.send("done").unwrap();
            Ok(())
        })
    };
    let cx = program(cx, &seen, task, false);
    cx.quit();
    assert_eq!((seen.all(), told.try_recv()), (vec!["work".to_owned()], Ok("done")));
}

/// After an end that came through `windows::quit`, the system's part has nothing left to do.
#[gpui::test]
fn it_runs_once_when_the_program_quits(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, |_| Task::ready(Ok(())), false);
    end(&cx, &seen);
    cx.quit();
    assert_eq!(seen.all(), ["work", "end"]);
}

/// GPUI would end the program with its last window, except on macOS, and ask nobody.
#[gpui::test]
fn the_last_window_ends_the_program_as_quit_does(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, |_| Task::ready(Ok(())), false);
    cx.clone()
        .update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
    cx.run_until_parked();
    cx.clone().update(|cx| windows::close("main", cx));
    cx.run_until_parked();
    let all = seen.all();
    assert_eq!(all, if cfg!(target_os = "macos") { vec![] } else { vec!["work"] });
}
