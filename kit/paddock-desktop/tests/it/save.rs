use futures::FutureExt;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, Task, TestAppContext, Window};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::save::{ask_file, ask_folder, ask_where, save};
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

/// Nobody could see that the program is still there.
#[gpui::test]
fn without_a_window_the_end_waits_two_seconds_for_a_file(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let _writing = app.cx.update(paddock_desktop::save::pretend);
    let ended = Rc::<Cell<bool>>::default();
    let tell = ended.clone();
    app.cx.update(|cx| {
        windows::end(cx, move |_| tell.set(true));
        // On Windows and Linux this alone would end the program too.
        windows::close("main", cx);
    });
    app.cx.executor().advance_clock(Duration::from_millis(1900));
    app.cx.run_until_parked();
    assert!(!ended.get(), "it may be there soon");
    app.cx.executor().advance_clock(Duration::from_millis(200));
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

#[gpui::test]
fn a_folder_is_asked_for_and_none_is_an_answer(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    for chosen in [Some(PathBuf::from("photos")), None] {
        let asked = app.cx.update(ask_folder);
        app.cx.simulate_path_prompt_response(|options| {
            assert!(options.directories && !options.files && !options.multiple);
            chosen.clone().map(|folder| vec![folder])
        });
        app.cx.run_until_parked();
        assert_eq!(asked.now_or_never().unwrap().unwrap(), chosen);
    }
}

#[gpui::test]
fn a_file_is_asked_for_and_another_kind_is_refused_in_words(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let ask = |endings, chosen: Option<&str>| {
        let asked = app.cx.update(|cx| ask_file("Import", endings, cx));
        app.cx.simulate_path_prompt_response(|options| {
            assert!(options.files && !options.directories && !options.multiple);
            assert_eq!(options.prompt.as_deref(), Some("Import"));
            chosen.map(|file| vec![file.into()])
        });
        app.cx.run_until_parked();
        let answer = asked.now_or_never().unwrap();
        answer.map(|file| file.map(|f| f.display().to_string())).map_err(|e| e.to_string())
    };
    let lists: &[&str] = &["txt", "csv"];
    let refused = Err("Choose a file that ends with .txt or .csv.".to_owned());
    for (endings, chosen, answer) in [
        (lists, None, Ok(None)),
        (lists, Some("list.txt"), Ok(Some("list.txt".to_owned()))),
        (lists, Some("LIST.CSV"), Ok(Some("LIST.CSV".to_owned()))),
        (lists, Some("list.txt.exe"), refused.clone()),
        (lists, Some("txt"), refused),
        (&[], Some("hosts"), Ok(Some("hosts".to_owned()))),
    ] {
        assert_eq!(ask(endings, chosen), answer, "{chosen:?}");
    }
}
