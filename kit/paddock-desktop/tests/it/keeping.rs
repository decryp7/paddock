//! What a program keeps on the disk while it runs: when it is written, and what the person hears when it can't be.

use futures::FutureExt;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{App, AppContext, Context, IntoElement, Render, Task, TestAppContext, Window};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::keeping::{self, Kept, Write};
use paddock_desktop::{dialogs, layout, windows};
use paddock_workbench::layout::LayoutStore;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Main;

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Main")
    }
}

/// A file in memory, and the state that it keeps.
#[derive(Clone)]
struct File {
    now: Rc<Cell<u32>>,
    written: Arc<Mutex<Vec<u32>>>,
    full: Arc<AtomicBool>,
    kept: Kept,
}

impl File {
    fn new(name: &'static str, cx: &TestAppContext) -> Self {
        let (now, written, full) = (
            Rc::new(Cell::new(0)),
            Arc::<Mutex<Vec<u32>>>::default(),
            Arc::<AtomicBool>::default(),
        );
        let (state, disk, refuses) = (now.clone(), written.clone(), full.clone());
        let read = move |_: &mut App| -> Option<Write> {
            let (copy, disk, refuses) = (state.get(), disk.clone(), refuses.clone());
            Some(Box::new(move || {
                anyhow::ensure!(!refuses.load(Ordering::SeqCst), "The disk is full.");
                disk.lock().unwrap().push(copy);
                Ok(())
            }))
        };
        let kept = cx.update(|cx| keeping::keep(name, read, cx));
        Self { now, written, full, kept }
    }

    /// The person changes something: now it is `now`.
    fn change(&self, now: u32, cx: &TestAppContext) {
        self.now.set(now);
        cx.update(|cx| self.kept.changed(cx));
    }

    fn written(&self) -> Vec<u32> {
        self.written.lock().unwrap().clone()
    }

    fn refuses(&self, refuses: bool) {
        self.full.store(refuses, Ordering::SeqCst);
    }
}

/// A program with a main window.
struct Run {
    cx: TestAppContext,
    main: Page,
}

impl Run {
    fn new(cx: &TestAppContext) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        cx.update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
        cx.run_until_parked();
        let main = cx.read(|cx| windows::get("main", cx)).expect("the window is open");
        Self {
            main: Page::new("main", main, &cx),
            cx,
        }
    }

    fn wait(&self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
    }

    fn question(&self) -> Option<Page> {
        let window = self.cx.read(|cx| dialogs::blocking(self.main.window().window_id(), cx))?;
        Some(Page::new("question", window, &self.cx))
    }

    /// The program is asked to end. Says whether it did.
    fn end(&self) -> Rc<Cell<bool>> {
        let ended = Rc::<Cell<bool>>::default();
        let tell = ended.clone();
        self.cx.update(|cx| windows::end(cx, move |_| tell.set(true)));
        self.cx.run_until_parked();
        ended
    }
}

#[gpui::test]
fn changes_in_a_row_are_written_once_and_never_later_than_3_seconds(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let file = File::new("the files", &run.cx);
    for n in 1..=20 {
        file.change(n, &run.cx);
        run.wait(50);
    }
    assert_eq!(file.written(), [0; 0], "it waits for the next change");
    run.wait(300);
    assert_eq!(file.written(), [20]);
    // A change every 200 ms, for 6 s and a little more: they never pause.
    for n in 21..=51 {
        file.change(n, &run.cx);
        run.wait(200);
    }
    let written = file.written().len() - 1;
    assert_eq!(written, 2, "once in 3 s: {:?}", file.written());
}

/// Tried again after 30 s and said once. At the end the person decides; whoever stays can go on working, and what he does then is written.
#[gpui::test]
fn what_the_disk_refuses_is_said_once_and_asked_about_at_the_end(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let file = File::new("the files of this window", &run.cx);
    file.refuses(true);
    file.change(1, &run.cx);
    run.wait(1000);
    assert!(run.question().is_none(), "the first time it may go by");
    run.wait(31_000);
    let said = run.question().expect("it is said");
    assert!(
        said.shows(
            "What you change in the files of this window is lost when the program ends. It tries again by itself. The disk is full."
        )
    );
    said.press("escape");
    run.wait(31_000);
    assert!(run.question().is_none(), "it is said once");
    let ended = run.end();
    let asked = run.question().expect("the program ends");
    assert!(asked.shows("What you changed last in the files of this window is lost then. The disk is full."));
    asked.press("escape");
    run.cx.run_until_parked();
    assert!(!ended.get());
    file.refuses(false);
    file.change(2, &run.cx);
    run.wait(300);
    assert_eq!(file.written(), [2]);
    assert!(run.end().get() && run.question().is_none());
}

/// One question names them all, while the program runs and at its end.
#[gpui::test]
fn the_layout_and_a_file_that_fail_together_are_one_question(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    // The layout's store writes on threads of its own.
    run.cx.executor().allow_parking();
    let folder = paddock_testkit::tempdir();
    let config = folder.path().join("config");
    std::fs::write(&config, "in the way").unwrap();
    run.cx.update(|cx| {
        layout::start_with(Some(config.join("layout.json")), cx);
        layout::remember("view", serde_json::Map::new(), cx);
    });
    let file = File::new("the files", &run.cx);
    file.refuses(true);
    file.change(1, &run.cx);
    run.wait(1000);
    run.wait(31_000);
    let why = LayoutStore::open(config.join("layout.json")).set("view", Some(serde_json::json!({})));
    let both = format!("\n- the windows and panels: {}\n- the files: The disk is full.", why.unwrap_err());
    let said = run.question().expect("it is said");
    assert!(said.shows(&format!(
        "What you change is lost when the program ends. It tries again by itself.{both}"
    )));
    said.press("escape");
    run.cx.run_until_parked();
    assert!(run.question().is_none(), "the other one has no question of its own");
    run.wait(31_000);
    assert!(run.question().is_none(), "it is said once");
    let ended = run.end();
    let asked = run.question().expect("the program ends");
    assert!(asked.shows(&format!("What you changed last is lost then:{both}")));
    asked.click("quit");
    run.cx.run_until_parked();
    assert!(ended.get() && run.question().is_none());
}

/// A disk in the network that sleeps, for example.
#[gpui::test]
fn one_that_hangs_holds_up_no_other(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let [hangs, other] = ["the files far away", "the files"].map(|name| File::new(name, &run.cx));
    run.cx.update(|cx| windows::pretend_stuck("the files far away", cx));
    for file in [&hangs, &other] {
        file.change(1, &run.cx);
    }
    run.wait(300);
    assert_eq!((hangs.written(), other.written()), (vec![], vec![1]));
    for file in [&hangs, &other] {
        file.change(2, &run.cx);
    }
    let ended = run.end();
    assert_eq!(other.written(), [1, 2]);
    run.wait(10_000);
    let asked = run.question().expect("one isn't stored");
    assert!(asked.shows("What you changed last in the files far away is lost then. The disk does not answer."));
    asked.click("quit");
    run.cx.run_until_parked();
    assert!(ended.get());
}

/// A window closes, and its file goes. Nothing may make it again.
#[gpui::test]
fn after_a_stop_nothing_is_written(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let file = File::new("the files", &run.cx);
    file.change(1, &run.cx);
    let stopped = run.cx.update(|cx| file.kept.stop(cx));
    run.wait(1000);
    assert!(stopped.now_or_never().is_some() && file.written().is_empty());
    file.change(2, &run.cx);
    run.wait(1000);
    let stored = run.cx.update(|cx| file.kept.stored(cx));
    run.cx.run_until_parked();
    assert!(stored.now_or_never().unwrap().is_err() && file.written().is_empty());
    assert!(run.end().get() && file.written().is_empty());
}

/// The write is on its way, and has not begun.
#[gpui::test(iterations = 10)]
fn a_stop_calls_off_a_write_that_has_not_begun(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let copied = Rc::<Cell<bool>>::default();
    let (tell, written) = (copied.clone(), Arc::<AtomicBool>::default());
    let disk = written.clone();
    let read = move |_: &mut App| -> Option<Write> {
        tell.set(true);
        let disk = disk.clone();
        Some(Box::new(move || {
            disk.store(true, Ordering::SeqCst);
            Ok(())
        }))
    };
    let kept = run.cx.update(|cx| keeping::keep("the files", read, cx));
    let stored = run.cx.update(|cx| kept.stored(cx));
    while !copied.get() {
        run.cx.executor().tick();
    }
    let stopped = run.cx.update(|cx| kept.stop(cx));
    run.cx.run_until_parked();
    assert!(!written.load(Ordering::SeqCst) && stopped.now_or_never().is_some());
    assert!(stored.now_or_never().unwrap().is_err(), "nobody is told that it is stored");
}

/// Nobody can be asked. The last change is written, before the program's last work and after it.
#[gpui::test]
fn the_end_by_the_system_writes_the_last_change(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let file = File::new("the files", &run.cx);
    file.change(7, &run.cx);
    run.cx.quit();
    assert_eq!(file.written().last(), Some(&7));
}

/// An import begins when its files are on record, for example.
#[gpui::test]
fn stored_ends_with_the_state_of_now_or_with_the_reason(cx: &mut TestAppContext) {
    struct Files(Vec<u32>, Option<Task<anyhow::Result<()>>>);
    let run = Run::new(cx);
    let written = Arc::<Mutex<Vec<u32>>>::default();
    let refuses = Arc::<AtomicBool>::default();
    let files = run.cx.update(|cx| cx.new(|_| Files(vec![], None)));
    let (state, disk, full) = (files.downgrade(), written.clone(), refuses.clone());
    let read = move |cx: &mut App| -> Option<Write> {
        let (copy, disk, full) = (state.upgrade()?.read(cx).0.clone(), disk.clone(), full.clone());
        Some(Box::new(move || {
            anyhow::ensure!(!full.load(Ordering::SeqCst), "The disk is full.");
            *disk.lock().unwrap() = copy;
            Ok(())
        }))
    };
    let kept = run.cx.update(|cx| keeping::keep("the files", read, cx));
    // From the view itself, which nobody can read meanwhile.
    let ask = |file: u32| {
        let kept = kept.clone();
        run.cx.update(|cx| {
            files.update(cx, |files, cx| {
                files.0.push(file);
                files.1 = Some(kept.stored(cx));
            })
        });
        run.cx.run_until_parked();
        let asked = run.cx.update(|cx| files.update(cx, |files, _| files.1.take()));
        asked.unwrap().now_or_never().expect("it ended").map_err(|e| e.to_string())
    };
    assert_eq!(ask(1), Ok(()));
    assert_eq!(*written.lock().unwrap(), [1]);
    refuses.store(true, Ordering::SeqCst);
    assert_eq!(ask(2), Err("The disk is full.".into()));
    assert_eq!(*written.lock().unwrap(), [1]);
}

/// Two windows may call their files the same. At the end each of them counts for itself.
#[gpui::test]
fn two_of_one_name_are_both_written_at_the_end(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let files = ["the files", "the files"].map(|name| File::new(name, &run.cx));
    for file in &files {
        file.change(1, &run.cx);
    }
    run.cx.update(|cx| windows::pretend_stuck("the files", cx));
    run.end();
    assert_eq!(files.each_ref().map(|file| file.written().last().copied()), [None, Some(1)]);
}

/// The settings have that name already, and the end would say of this one that it is the settings.
#[gpui::test]
fn the_question_tells_two_of_one_name_apart(cx: &mut TestAppContext) {
    let run = Run::new(cx);
    let files = ["the files", "the files", "settings"].map(|name| File::new(name, &run.cx));
    for file in &files {
        file.refuses(true);
        file.change(1, &run.cx);
    }
    run.end();
    let why = "The disk is full.";
    let lines = format!("\n- the files: {why}\n- the files (2): {why}\n- settings (3): {why}");
    let asked = run.question().expect("the program ends");
    assert!(asked.shows(&format!("What you changed last is lost then:{lines}")));
    asked.click("quit");
    run.cx.run_until_parked();
}
