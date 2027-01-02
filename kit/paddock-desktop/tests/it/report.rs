use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, TestAppContext, Window, px};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::jobs::{self, JobRegistry};
use paddock_desktop::report::{self, AppInfo, Content, Section, SectionContext, SectionFile, SectionOutput};
use paddock_desktop::{browser, dialogs, layout, save, windows};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

struct Main;

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Main")
    }
}

/// What the program adds of its own. It holds what must not get out.
struct Notes(String);

impl Section for Notes {
    fn id(&self) -> &str {
        "notes"
    }

    fn collect(&self, _: &SectionContext<'_>) -> SectionOutput {
        let mut out = SectionOutput::one(SectionFile::app("notes.txt", "What the agent said", Content::Text(self.0.clone())));
        out.notes.push("The agent's older log can't be read.".into());
        out
    }
}

struct App {
    cx: TestAppContext,
    main: Page,
    page: Page,
}

impl App {
    fn new(cx: &TestAppContext, home: &Path) -> Self {
        let notes = Notes(private());
        let dirs = crate::app::dirs(home).1;
        dirs.ensure().unwrap();
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            assert!(report::show(cx).is_none(), "the program has no reports yet");
            let info = AppInfo::new("kit-test", "Kit test", "1.2.3", "");
            let jobs = Arc::new(JobRegistry::new(jobs::news().0));
            report::start(info, dirs, |setup| setup.section(Arc::new(notes)), jobs, cx);
        });
        cx.executor().allow_parking();
        cx.update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
        cx.update(|cx| drop(report::show(cx)));
        cx.run_until_parked();
        let page = |name: &str| Page::new("window", cx.read(|cx| windows::get(name, cx)).unwrap(), &cx);
        let (main, page) = (page("main"), page("report"));
        page.resize(700.0, 1400.0);
        Self { cx, main, page }
    }

    /// The person chooses this place, or none.
    fn choose(&self, place: Option<PathBuf>) {
        self.cx.run_until_parked();
        assert!(self.cx.did_prompt_for_new_path());
        self.cx.simulate_new_path_selection(move |_| place);
    }

    /// Goes on until the file is being written, and no further.
    fn until_it_writes(&self) {
        for _ in 0..1000 {
            let writes = self.cx.read(report::writes);
            if writes {
                return;
            }
            self.cx.executor().tick();
        }
        panic!("nothing is written");
    }
}

fn home() -> String {
    std::env::home_dir().unwrap().display().to_string()
}

fn private() -> String {
    // A text that looks like a secret stands in no file of the repository.
    let secret = format!("{}={}", "password", "x7Q".repeat(6));
    format!(
        "{secret}\nopened {}\nmail to {}@example.org\n",
        Path::new(&home()).join("plans.txt").display(),
        "ann"
    )
}

/// The files of a saved report.
fn files(report: &Path) -> BTreeMap<String, String> {
    let mut all = zip::ZipArchive::new(std::fs::File::open(report).unwrap()).unwrap();
    let names: Vec<_> = all.file_names().map(|name| name.unwrap().into_owned()).collect();
    let read = |name: String| {
        let mut text = String::new();
        all.by_name(&name).unwrap().read_to_string(&mut text).unwrap();
        (name, text)
    };
    names.into_iter().map(read).collect()
}

#[gpui::test]
fn the_person_sees_what_is_in_it_and_chooses_the_place(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    assert!(app.page.shows("notes.txt") && app.page.shows("What the agent said"));
    assert!(app.page.shows("The agent's older log can't be read."));
    // What happens to it and what is never in it is said before anything is saved.
    for words in [
        "Reports of problems are often public. Look through the file first.",
        "The contents of your documents and files.",
        "Passwords, tokens and keys. They are replaced where the program can recognise them.",
        "Your user name, home folder, computer name, e-mail addresses and IP addresses. They are replaced. Addresses of this computer and \
         of private networks stay, because they help to find the fault.",
        "Names of files and folders become codes where the program recognises them. In the middle of a sentence one may remain, and so may \
         other computers' names and text that the program imported or showed.",
    ] {
        assert!(app.page.shows(words), "{words}");
    }
    app.page.click("report-typed").type_text("It stops at noon.");
    app.cx.run_until_parked();
    assert!(!app.cx.did_prompt_for_new_path(), "nothing is saved before the person says so");
    app.page.click("save-report");
    let place = folder.path().join("report.zip");
    assert!(app.page.shows("Choose where to save the report.") && !place.exists());
    app.choose(Some(place.clone()));
    app.cx.run_until_parked();
    // The place is shown as the system names it: on macOS the folder for tests is a link.
    let real = folder.path().canonicalize().unwrap().join("report.zip");
    let shown = |path: &Path| app.page.shows(&path.display().to_string());
    assert!(app.page.shows("The report is saved.") && (shown(&place) || shown(&real)));
    let files = files(&place);
    assert_eq!(files["description.txt"], "It stops at noon.");
    for (name, text) in &files {
        assert!(app.page.shows(name), "{name} is in the file, and nobody saw it before");
        for hidden in [&home(), "x7Q", "ann@example.org", "plans"] {
            assert!(!text.contains(hidden), "{name} holds what must not get out");
        }
    }
    // The name is a code, and what it stands for is on this computer only.
    let notes = &files["notes.txt"];
    let code = &notes[notes.find("name-").unwrap()..];
    let code = &code[..code.find('\n').unwrap()];
    assert!(code.ends_with(".txt"), "{code}");
    let list = crate::app::dirs(folder.path()).1.logs().join("kit-test-names.txt");
    assert!(app.page.shows(&list.display().to_string()));
    let names = std::fs::read_to_string(&list).unwrap();
    assert!(names.contains(&format!("{code} stands for plans.txt\n")), "{names}");
    app.page.click("done");
    app.cx.run_until_parked();
    assert!(app.cx.read(|cx| windows::get("report", cx)).is_none());
}

#[gpui::test]
fn whoever_chooses_no_place_can_go_on(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    app.page.click("save-report");
    app.choose(None);
    app.cx.run_until_parked();
    assert!(app.page.shows("Nothing was saved."));
    app.page.click("save-report");
    let place = folder.path().join("report.zip");
    app.choose(Some(place.clone()));
    app.cx.run_until_parked();
    assert!(place.exists());
}

#[gpui::test]
fn the_person_can_stop_it(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    app.page.click("save-report");
    let place = folder.path().join("report.zip");
    app.choose(Some(place.clone()));
    app.until_it_writes();
    app.cx.update(report::stop);
    app.cx.run_until_parked();
    assert!(app.page.shows("Saving was stopped. Nothing was written.") && !place.exists());
}

/// In the window, and when that is closed, in a dialog.
#[gpui::test]
fn why_it_was_not_saved_is_said(cx: &mut TestAppContext) {
    for closed in [false, true] {
        let folder = paddock_testkit::tempdir();
        let app = App::new(cx, folder.path());
        app.page.click("save-report");
        app.cx.run_until_parked();
        if closed {
            app.cx.update(|cx| windows::close("report", cx));
            app.cx.update(|cx| windows::to_front("main", cx));
        }
        app.choose(Some(folder.path().join("report.txt")));
        app.cx.run_until_parked();
        let why = "Save the report as a file ending in .zip.";
        let dialog = app.cx.read(|cx| dialogs::blocking(app.main.window().window_id(), cx));
        assert_eq!(dialog.is_some(), closed);
        // The person reads why it failed. Whoever wants to quit meanwhile isn't asked about a file that is being saved.
        app.cx.update(|cx| windows::end(cx, |_| {}));
        app.cx.executor().advance_clock(Duration::from_secs(60));
        app.cx.run_until_parked();
        assert!(dialog.is_none_or(|d| app.cx.read(|cx| dialogs::blocking(d.window_id(), cx)).is_none()));
        match dialog {
            Some(dialog) => Page::new("dialog", dialog, &app.cx).press("escape"),
            None => &app.page,
        };
        assert!(closed || app.page.shows(why));
    }
}

/// The person quits in the moment in which the file is written.
#[gpui::test(iterations = 20)]
fn the_program_waits_for_it_at_the_end(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    app.page.click("save-report");
    let place = folder.path().join("report.zip");
    app.choose(Some(place.clone()));
    app.until_it_writes();
    let there = Rc::<RefCell<Option<bool>>>::default();
    let tell = there.clone();
    app.cx
        .update(|cx| windows::end(cx, move |_| *tell.borrow_mut() = Some(place.exists())));
    app.cx.run_until_parked();
    assert_eq!(*there.borrow(), Some(true));
}

/// Nothing is being written while the person still chooses the place, so the system waits for nothing.
#[gpui::test]
fn the_system_does_not_wait_for_a_choice(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    app.page.click("save-report");
    app.cx.run_until_parked();
    assert!(app.cx.did_prompt_for_new_path());
    // The layout has the program see its end. Without parking, a wait moves the clock of the test.
    app.cx.update(|cx| layout::start_with(None, cx));
    app.cx.executor().forbid_parking();
    let before = app.cx.executor().now();
    app.cx.quit();
    assert_eq!(app.cx.executor().now(), before);
}

/// Text typed after the first look is counted in what is shown.
#[gpui::test]
fn what_is_typed_is_in_what_the_person_sees(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    assert!(app.page.shows("No description"));
    app.page.click("report-typed").type_text("Noon");
    app.cx.executor().advance_clock(Duration::from_secs(1));
    app.cx.run_until_parked();
    assert!(app.page.shows("Your description (4 characters)"));
}

#[gpui::test]
fn the_log_folder_opens_from_there(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let app = App::new(cx, folder.path());
    let opened = app.cx.clone().update(|cx| browser::pretend(None, cx));
    app.page.click("open-logs");
    app.cx.run_until_parked();
    let logs = crate::app::dirs(folder.path()).1.logs().display().to_string();
    assert_eq!(*opened.lock().unwrap(), [logs]);
}

/// The report doesn't land where another file was saved last, such as beside a log.
#[gpui::test]
fn a_report_has_a_last_folder_of_its_own(cx: &mut TestAppContext) {
    let (other, folder) = (paddock_testkit::tempdir(), paddock_testkit::tempdir());
    let app = App::new(cx, folder.path());
    app.cx.update(|cx| layout::start_with(None, cx));
    // Where the system's window begins.
    let begins = |place: PathBuf| {
        app.cx.run_until_parked();
        let begins = Rc::<RefCell<PathBuf>>::default();
        let tell = begins.clone();
        app.cx.simulate_new_path_selection(move |folder| {
            *tell.borrow_mut() = folder.to_path_buf();
            Some(place)
        });
        app.cx.run_until_parked();
        begins.take()
    };
    app.cx.update(|cx| save::ask_where("a.txt", cx)).detach();
    begins(other.path().join("a.txt"));
    app.page.click("save-report");
    assert_ne!(begins(folder.path().join("report.txt")), other.path());
    app.page.click("save-report");
    assert_eq!(begins(folder.path().join("report.zip")), folder.path());
}

/// The window of a report that was saved.
fn saved(names: report::NameList, cx: &TestAppContext) -> Page {
    let reply = report::PreviewReply {
        token: "1".into(),
        preview: report::Preview {
            files: vec![],
            total_bytes: 0,
            redactions: report::RedactionCounts {
                names: 31,
                ..Default::default()
            },
            notes: vec![],
        },
    };
    let ended = report::SaveOutcome::Saved(report::Saved {
        path: "/desk/report.zip".into(),
        bytes: 1,
        files: 1,
        names,
    });
    cx.update(|cx| drop(report::pretend(reply, Some(ended), cx)));
    // The window opens in the work that waits now.
    cx.run_until_parked();
    Page::new("report", cx.read(|cx| windows::get("report", cx)).unwrap(), cx)
}

#[gpui::test]
fn in_the_smallest_window_a_saved_report_leaves_the_page_at_least_120_pixels(cx: &mut TestAppContext) {
    let names = report::NameList::Written {
        path: "/logs/names.txt".into(),
        missing: 1200,
    };
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| ());
    let page = saved(names, &cx);
    page.resize(520.0, 420.0);
    let height = page.whole("report-page").size.height;
    assert!(height >= px(120.0), "the page has {height}");
    for part in ["The report is saved.", "1,200 names didn't fit into it.", "open-logs", "done"] {
        page.whole(part);
    }
    assert_eq!(page.cut_off(), Vec::<String>::new());
}

/// Nobody can look up the codes of a report whose list wasn't written, or the names that didn't fit into it.
#[gpui::test]
fn what_became_of_the_list_of_names_is_said(cx: &mut TestAppContext) {
    let written = |missing| report::NameList::Written {
        path: "/logs/names.txt".into(),
        missing,
    };
    let not = report::NameList::NotWritten {
        message: "the disk is full".into(),
    };
    let why = "What the codes in it stand for could not be written down, so nobody can look them up later. Reason: the disk is full.";
    let missing = ["1 name didn't fit into it.", "1,200 names didn't fit into it."];
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| ());
    for (names, said) in [
        (report::NameList::NotNeeded, vec![]),
        (written(0), vec![]),
        (written(1), vec![missing[0]]),
        (written(1200), vec![missing[1]]),
        (not, vec![why]),
    ] {
        let page = saved(names, &cx);
        page.resize(700.0, 1400.0);
        assert!(page.shows("Taken out of the files: 31 names of files and folders."));
        for words in [missing[0], missing[1], why] {
            assert_eq!(page.shows(words), said.contains(&words), "{words}");
        }
        cx.update(|cx| windows::close("report", cx));
        cx.run_until_parked();
    }
}
