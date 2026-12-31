//! What a program does as its last work, whichever way it ends.

use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext, Context, IntoElement, Render, Result, Task, TestAppContext, Window};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::windows::{self, Ended, LastWork, Worked};
use paddock_desktop::{dialogs, layout, save};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
fn program(cx: &TestAppContext, seen: &Seen, task: impl Fn(&mut App) -> Task<Result<Ended>> + 'static, must_end: bool) -> TestAppContext {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let seen = seen.clone();
    cx.clone().update(|cx| {
        windows::before_end("the agent", cx, move |_, cx| {
            seen.note("work");
            let told = seen.clone();
            LastWork {
                // clock: data — the limit runs on GPUI's clock, which only the test moves on
                limit: LIMIT,
                task: task(cx),
                must_end,
                if_stays: Some(Box::new(move |worked, _| {
                    told.note(match worked {
                        Worked::Done(_) => "stays, it is done".to_owned(),
                        Worked::Failed(why) => format!("stays: {why}"),
                        Worked::TooLate => "stays, it is late".to_owned(),
                    });
                })),
                if_ends: None,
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
            Ok(Ended::Everything)
        })
    };
    let cx = program(cx, &seen, task, false);
    end(&cx, &seen);
    let second = seen.clone();
    cx.clone().update(|cx| windows::end(cx, move |_| second.note("the second end")));
    cx.run_until_parked();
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
        (true, false, "stays: it is busy"),
        (true, true, "stays, it is late"),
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
    let cx = program(cx, &seen, |_| Task::ready(Ok(Ended::Everything)), false);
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
            Ok(Ended::Everything)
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
    let cx = program(cx, &seen, |_| Task::ready(Ok(Ended::Everything)), false);
    end(&cx, &seen);
    cx.quit();
    assert_eq!(seen.all(), ["work", "end"]);
}

/// GPUI would end the program with its last window, except on macOS, and ask nobody.
#[gpui::test]
fn the_last_window_ends_the_program_as_quit_does(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, |_| Task::ready(Ok(Ended::Everything)), false);
    cx.clone()
        .update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
    cx.run_until_parked();
    cx.clone().update(|cx| windows::close("main", cx));
    cx.run_until_parked();
    let all = seen.all();
    assert_eq!(all, if cfg!(target_os = "macos") { vec![] } else { vec!["work"] });
}

/// The person quits, a window asks, and before the answer the system ends the program.
#[gpui::test]
fn it_runs_when_the_system_ends_the_program_while_a_window_asks(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, |_| Task::ready(Ok(Ended::Everything)), false);
    cx.clone().update(|cx| {
        drop(windows::show("main", window_options(), cx, |window, cx| {
            windows::before_close(window, cx, |_, cx| Some(cx.spawn(async |_| std::future::pending().await)));
            cx.new(|_| Main)
        }));
    });
    cx.run_until_parked();
    end(&cx, &seen);
    assert_eq!(seen.all(), [""; 0]);
    cx.quit();
    assert_eq!(seen.all(), ["work"]);
}

/// The work that an ordinary end has begun is waited for, and not begun again.
#[gpui::test]
fn the_system_waits_for_work_that_runs(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let done = Arc::new(AtomicBool::new(false));
    let tell = done.clone();
    let task = move |cx: &mut App| {
        let tell = tell.clone();
        cx.background_spawn(async move {
            gpui::test_support::many_steps().await;
            tell.store(true, Ordering::SeqCst);
            Ok(Ended::Everything)
        })
    };
    let cx = program(cx, &seen, task, false);
    let ended = seen.clone();
    cx.clone().update(|cx| windows::end(cx, move |_| ended.note("end")));
    while seen.0.borrow().is_empty() {
        cx.executor().tick();
    }
    cx.quit();
    assert_eq!((seen.all(), done.load(Ordering::SeqCst)), (vec!["work".to_owned()], true));
}

/// Work that takes a second of the test's clock.
fn a_second(cx: &mut App) -> Task<Result<Ended>> {
    let second = cx.background_executor().timer(Duration::from_secs(1));
    cx.background_spawn(async move {
        second.await;
        Ok(Ended::Everything)
    })
}

/// The windows work during the last work. Here the person chooses the place of a file, and it can't be saved there.
#[gpui::test]
fn a_file_saved_during_the_last_work_is_waited_for(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, a_second, false);
    cx.clone()
        .update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    let make = || Err(anyhow::anyhow!("the disk is full"));
    let _saved = cx.clone().update(|cx| save::save(main, "week.md", make, cx));
    cx.run_until_parked();
    end(&cx, &seen);
    cx.simulate_new_path_selection(|folder| Some(folder.join("week.md")));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(seen.all(), ["work"], "the person hasn't read yet that it isn't saved");
    let said = cx.read(|cx| dialogs::blocking(main.window_id(), cx));
    Page::new("failure", said.expect("it is said"), &cx).press("escape");
    cx.run_until_parked();
    assert_eq!(seen.all(), ["end"]);
}

/// Nobody can answer any more, but what a window does before it closes is done.
#[gpui::test]
fn each_window_does_its_last_things_when_the_system_ends_the_program(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, |_| Task::ready(Ok(Ended::Everything)), false);
    let asked = seen.clone();
    cx.clone().update(|cx| {
        drop(windows::show("main", window_options(), cx, |window, cx| {
            windows::before_close(window, cx, move |_, cx| {
                asked.note("the window");
                Some(cx.spawn(async |_| std::future::pending().await))
            });
            cx.new(|_| Main)
        }));
    });
    cx.run_until_parked();
    cx.quit();
    assert_eq!(seen.all(), ["the window", "work"]);
}

/// The person wants to stay after all, and the program can start again what its work has ended.
#[gpui::test]
fn a_program_that_stays_after_its_last_work_hears_that(cx: &mut TestAppContext) {
    let seen = Seen::default();
    let cx = program(cx, &seen, a_second, false);
    let folder = paddock_testkit::tempdir();
    let config = folder.path().join("config");
    std::fs::create_dir(&config).unwrap();
    cx.clone().update(|cx| {
        layout::start_with(Some(config.join("layout.json")), cx);
        let sizes = layout::Sizes {
            default: (900.0, 600.0),
            min: (400.0, 300.0),
        };
        drop(layout::show_window("main", sizes, cx, |_, cx| cx.new(|_| Main)));
    });
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    end(&cx, &seen);
    // Meanwhile the window gets another size, and a file stands in the place of the folder.
    std::fs::remove_dir_all(&config).unwrap();
    std::fs::write(&config, "").unwrap();
    Page::new("main", main, &cx).resize(700.0, 500.0);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let question = cx.read(|cx| dialogs::blocking(main.window_id(), cx));
    Page::new("question", question.expect("it is asked"), &cx).press("escape");
    cx.run_until_parked();
    assert_eq!(seen.all(), ["work", "stays, it is done"]);
}
