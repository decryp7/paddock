use futures::FutureExt;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, Task, TestAppContext, Window};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::save::{ask_where, save};
use paddock_desktop::{dialogs, layout, windows};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

struct Main;

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Main")
    }
}

struct App {
    cx: TestAppContext,
    main: Page,
}

impl App {
    fn new(cx: &TestAppContext, file: Option<PathBuf>) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| layout::start_with(file, cx));
        cx.executor().allow_parking();
        cx.update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
        cx.run_until_parked();
        let main = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        Self { cx, main }
    }

    fn save(&self, content: &'static str) -> Task<Option<PathBuf>> {
        self.cx
            .update(|cx| save(self.main.window(), "week.md", move || Ok(content.into()), cx))
    }

    /// The person chooses this place, or none. The answer is the folder that was offered.
    fn choose(&self, place: Option<&Path>) -> PathBuf {
        self.cx.run_until_parked();
        assert!(self.cx.did_prompt_for_new_path());
        let offered = Rc::<RefCell<PathBuf>>::default();
        let seen = offered.clone();
        let place = place.map(Path::to_owned);
        self.cx.simulate_new_path_selection(move |folder| {
            seen.replace(folder.to_owned());
            place
        });
        self.cx.run_until_parked();
        offered.take()
    }

    fn dialog(&self) -> Option<Page> {
        let dialog = self.cx.read(|cx| dialogs::blocking(self.main.window().window_id(), cx));
        dialog.map(|d| Page::new("dialog", d, &self.cx))
    }
}

#[gpui::test]
fn a_file_is_written_where_the_person_wants_it(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, None);
    let place = folder.path().join("week.md");
    std::fs::write(&place, "a longer text from before").unwrap();
    // The old file itself is left as it was: a write that breaks off harms nothing.
    let old = folder.path().join("old");
    // conformance: not-a-program — a text file of the test
    std::fs::hard_link(&place, &old).unwrap();
    let saved = app.save("new");
    app.choose(Some(&place));
    assert_eq!(saved.now_or_never(), Some(Some(place.clone())));
    assert_eq!(std::fs::read_to_string(&place).unwrap(), "new");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "a longer text from before");
    assert!(app.dialog().is_none());
}

#[gpui::test]
fn whoever_chooses_no_place_gets_no_file(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let saved = app.save("new");
    app.choose(None);
    assert_eq!(saved.now_or_never(), Some(None));
    assert!(app.dialog().is_none());
}

#[gpui::test]
fn a_file_that_was_not_saved_is_said_and_can_go_elsewhere(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, None);
    // A file stands where the folder should be.
    std::fs::write(folder.path().join("no-folder"), "").unwrap();
    let saved = app.save("new");
    app.choose(Some(&folder.path().join("no-folder").join("week.md")));
    app.dialog().expect("it is said").click("elsewhere");
    let place = folder.path().join("week.md");
    app.choose(Some(&place));
    assert_eq!(saved.now_or_never(), Some(Some(place.clone())));
    assert_eq!(std::fs::read_to_string(&place).unwrap(), "new");
}

#[gpui::test]
fn what_could_not_be_made_is_said_once(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, None);
    let make = || Err(anyhow::anyhow!("the agent doesn't answer"));
    let saved = app.cx.update(|cx| save(app.main.window(), "week.md", make, cx));
    app.choose(Some(&folder.path().join("week.md")));
    let dialog = app.dialog().expect("it is said");
    assert!(!dialog.shows("elsewhere"));
    dialog.press("escape");
    app.cx.run_until_parked();
    assert_eq!(saved.now_or_never(), Some(None));
    assert!(!folder.path().join("week.md").exists());
}

/// Two windows; saving over the first one fails.
fn failing(app: &App, before: impl FnOnce()) -> Task<Option<PathBuf>> {
    app.cx
        .update(|cx| drop(windows::show("other", window_options(), cx, |_, cx| cx.new(|_| Main))));
    let nowhere = paddock_testkit::tempdir().path().join("gone").join("week.md");
    let make = move || Err(anyhow::anyhow!("nothing for {}", nowhere.display()));
    let saved = app.cx.update(|cx| save(app.main.window(), "week.md", make, cx));
    app.cx.run_until_parked();
    before();
    app.choose(Some(Path::new("week.md")));
    saved
}

#[gpui::test]
fn a_failure_is_said_over_the_dialog_that_is_open(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let other = || dialogs::Question {
        title: "Another question".into(),
        message: "Yes?".into(),
        choices: vec![],
    };
    let saved = failing(&app, || app.cx.update(|cx| dialogs::ask(app.main.window(), other(), cx).detach()));
    let first = app.dialog().unwrap();
    let said = app.cx.read(|cx| dialogs::blocking(first.window().window_id(), cx));
    Page::new("failure", said.expect("it is said"), &app.cx).press("escape");
    app.cx.run_until_parked();
    assert_eq!(saved.now_or_never(), Some(None));
    first.press("escape");
}

#[gpui::test]
fn a_failure_is_said_when_its_window_is_closed(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let saved = failing(&app, || app.cx.update(|cx| windows::close("main", cx)));
    let other = app.cx.read(|cx| windows::get("other", cx)).unwrap();
    let said = app.cx.read(|cx| dialogs::blocking(other.window_id(), cx));
    Page::new("failure", said.expect("it is said"), &app.cx).press("escape");
    app.cx.run_until_parked();
    assert_eq!(saved.now_or_never(), Some(None));
}

#[gpui::test]
fn the_end_waits_until_a_failure_is_known(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let ended = Rc::<Cell<bool>>::default();
    let _saved = failing(&app, || {});
    let tell = ended.clone();
    app.cx.update(|cx| windows::end(cx, move |_| tell.set(true)));
    app.cx.executor().advance_clock(Duration::from_secs(60));
    app.cx.run_until_parked();
    assert!(!ended.get(), "the person doesn't know yet");
    let dialog = app.dialog().expect("it is said");
    assert!(
        app.cx.read(|cx| dialogs::blocking(dialog.window().window_id(), cx)).is_none(),
        "one question is enough"
    );
    dialog.press("escape");
    app.cx.run_until_parked();
    assert!(ended.get());
}

#[gpui::test]
fn the_folder_of_the_last_time_is_offered_again(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (file, reports) = (folder.path().join("layout.json"), folder.path().join("reports"));
    std::fs::create_dir(&reports).unwrap();
    for before in [None, Some(&reports)] {
        let app = App::new(cx, Some(file.clone()));
        let asked = app.cx.update(|cx| ask_where("week.md", cx));
        let offered = app.choose(Some(&reports.join("week.md")));
        assert_eq!(asked.now_or_never().unwrap().unwrap(), Some(reports.join("week.md")));
        match before {
            None => assert_eq!(Some(offered), std::env::home_dir()),
            Some(before) => assert_eq!(offered, *before),
        }
        app.cx.quit();
    }
    // A folder that is gone isn't.
    std::fs::remove_dir(&reports).unwrap();
    let app = App::new(cx, Some(file));
    app.cx.update(|cx| ask_where("week.md", cx).detach());
    assert_eq!(Some(app.choose(None)), std::env::home_dir());
}

/// The Dock's "Quit", or the end of the session: nobody can be asked then.
#[gpui::test]
fn a_file_that_is_being_written_is_there_when_the_system_ends_the_program(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, None);
    let place = folder.path().join("week.md");
    let (begins, begun) = std::sync::mpsc::channel();
    let make = move || {
        begins.send(())?;
        Ok(vec![b'x'; 1 << 20])
    };
    let _saved = app.cx.update(|cx| save(app.main.window(), "week.md", make, cx));
    app.cx.run_until_parked();
    let to = place.clone();
    app.cx.simulate_new_path_selection(move |_| Some(to));
    // As far as the content is made, and no further.
    while begun.try_recv().is_err() {
        assert!(app.cx.executor().tick(), "nobody makes the content");
    }
    app.cx.quit();
    assert_eq!(std::fs::metadata(&place).map(|m| m.len()).ok(), Some(1 << 20));
}
