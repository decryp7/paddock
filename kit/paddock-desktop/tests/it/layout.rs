//! What a program remembers of its windows, from one run to the next.

use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    App, AppContext, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Styled,
    TestAppContext, WeakEntity, Window, WindowBounds, div, px,
};
use paddock_desktop::dock::{self, Area, Content, Dock, Kind, Place, Start, Typed};
use paddock_desktop::{dialogs, layout, windows};
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

struct Text(FocusHandle);

impl Render for Text {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().track_focus(&self.0).child("text")
    }
}

impl Focusable for Text {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Content for Text {
    fn typed(&self, _: &App) -> Typed {
        Typed::Nothing
    }
}

const SIZES: layout::Sizes = layout::Sizes {
    default: (900.0, 600.0),
    min: (400.0, 300.0),
};

fn display(cx: &App) -> String {
    cx.primary_display().unwrap().uuid().unwrap().to_string()
}

/// A program in memory gets a display with a new name each time. A real one keeps its name.
fn on_this_display(file: &Path, cx: &App) {
    // The first run has no file yet, and one test has a file that is no JSON.
    let Ok(mut layouts) = std::fs::read(file)
        .map_err(drop)
        .and_then(|t| serde_json::from_slice::<Value>(&t).map_err(drop))
    else {
        return;
    };
    for window in ["window:main", "window:main-2"] {
        if let Some(name) = layouts.pointer_mut(&format!("/values/{window}/display")) {
            *name = json!(display(cx));
        }
    }
    std::fs::write(file, layouts.to_string()).unwrap();
}

/// One run of a program whose main window holds a dock.
struct Run {
    cx: TestAppContext,
    page: Page,
    dock: WeakEntity<Dock>,
}

impl Run {
    fn new(cx: &TestAppContext, file: &Path) -> Self {
        Self::with(cx, Some(file.to_owned()))
    }

    /// Without a file, as in safe mode.
    fn with(cx: &TestAppContext, file: Option<PathBuf>) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            if let Some(file) = &file {
                on_this_display(file, cx);
            }
            let text = |id| {
                Kind::new(id, id, gpui::component::IconName::Info, |_, _, _, cx| {
                    cx.new(|cx| Text(cx.focus_handle()))
                })
            };
            let two = Kind::new("sample.two", "Two", gpui::component::IconName::Info, |_, _, _, cx| {
                cx.new(|cx| Counter(cx.focus_handle(), 0))
            });
            // A memo is in no file, and a letter is in one.
            let typed = |id, in_file| {
                Kind::new(id, id, gpui::component::IconName::Info, move |_, saved, _, cx| {
                    cx.new(|cx| Memo {
                        text: saved.typed.clone().unwrap_or_default(),
                        in_file,
                        focus: cx.focus_handle(),
                    })
                })
            };
            let (memo, letter) = (typed("sample.memo", false), typed("sample.letter", true));
            dock::start(vec![text("sample.one"), two, memo, letter], cx);
            layout::start_with(file, cx);
        });
        // The store writes on threads of its own.
        cx.executor().allow_parking();
        Self::shown(cx)
    }

    /// The main window of a program that runs.
    fn shown(cx: TestAppContext) -> Self {
        Self::named(cx, "main")
    }

    /// Another window of the same kind in the same program.
    fn another(&self, name: &str) -> Self {
        Self::named(self.cx.clone(), name)
    }

    fn named(cx: TestAppContext, name: &str) -> Self {
        let named = layout::Name::new(name).unwrap();
        let panels = named.clone();
        let made = Rc::new(Cell::new(None));
        let dock = made.clone();
        drop(cx.update(|cx| {
            layout::show_window(named, SIZES, cx, move |window, cx| {
                let part = |area, panel| Start {
                    area,
                    size: 200.0,
                    panels: vec![panel],
                    hidden: false,
                };
                let parts = vec![part(Area::Left, "sample.one"), part(Area::Center, "sample.two")];
                let dock = cx.new(|cx| Dock::kept(panels, parts, window, cx));
                made.set(Some(dock.downgrade()));
                dock
            })
        }));
        cx.run_until_parked();
        let window = cx.read(|cx| windows::get(name, cx)).expect("the window is open");
        Self {
            page: Page::new(name, window, &cx),
            dock: dock.take().unwrap(),
            cx,
        }
    }

    fn hide(&self) {
        let mut cx = self.cx.clone();
        let hidden = cx.update_window(self.page.window(), |_, window, cx| {
            self.dock.update(cx, |dock, cx| dock.put("sample.one", Place::Hidden, window, cx))
        });
        hidden.unwrap().unwrap();
        cx.run_until_parked();
    }

    fn act(&self, f: impl FnOnce(&mut Dock, &mut Window, &mut Context<Dock>)) {
        let mut cx = self.cx.clone();
        let acted = cx.update_window(self.page.window(), |_, window, cx| {
            self.dock.update(cx, |dock, cx| f(dock, window, cx))
        });
        acted.unwrap().unwrap();
        cx.run_until_parked();
    }

    /// Opens the memo and types once.
    fn write_memo(&self) {
        self.act(|dock, window, cx| dock.show("sample.memo", window, cx));
        self.page.click("memo-");
        assert!(self.page.shows("memo-x"));
    }

    fn is_hidden(&self) -> bool {
        let place = self.cx.read(|cx| self.dock.upgrade().unwrap().read(cx).place("sample.one", cx));
        place == Place::Hidden
    }

    fn wait(&self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
    }

    /// The question that the main window waits for.
    fn dialog(&self) -> Option<Page> {
        let window = self.cx.read(|cx| dialogs::blocking(self.page.window().window_id(), cx))?;
        Some(Page::new("question", window, &self.cx))
    }

    /// The program is asked to end. Says whether it did.
    fn end(&self) -> Rc<Cell<bool>> {
        let ended = Rc::<Cell<bool>>::default();
        let tell = ended.clone();
        self.cx.clone().update(|cx| windows::end(cx, move |_| tell.set(true)));
        self.cx.run_until_parked();
        ended
    }

    fn quit(self) {
        self.cx.update(windows::quit);
        self.cx.run_until_parked();
    }
}

fn file() -> (impl Sized, PathBuf) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    (folder, file)
}

fn stored(file: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

#[gpui::test]
fn a_change_is_stored_soon(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    run.hide();
    assert!(!file.exists() || !stored(&file).to_string().contains("hidden"));
    run.cx.executor().advance_clock(Duration::from_millis(400));
    run.cx.run_until_parked();
    assert!(stored(&file).to_string().contains("hidden"));
    // Without its end, as when the program is killed.
    assert!(Run::new(cx, &file).is_hidden());
}

/// The person quits, or the system ends the program.
#[gpui::test]
fn the_end_of_the_program_stores_what_changed_just_now(cx: &mut TestAppContext) {
    for quits in [true, false] {
        let (_folder, file) = file();
        let run = Run::new(cx, &file);
        run.hide();
        run.page.resize(1000.0, 700.0);
        if quits {
            run.quit()
        } else {
            run.cx.quit()
        }
        let again = Run::new(cx, &file);
        assert!(again.is_hidden(), "quits: {quits}");
        assert_eq!(again.page.frame().size, gpui::size(px(1000.0), px(700.0)));
    }
}

#[gpui::test]
fn a_window_that_closes_comes_back_as_it_was(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    assert_eq!(run.page.frame().size, gpui::size(px(900.0), px(600.0)));
    run.hide();
    run.page.resize(1000.0, 700.0);
    run.page.vanish();
    let again = Run::shown(run.cx.clone());
    assert!(again.is_hidden());
    assert_eq!(again.page.frame().size, gpui::size(px(1000.0), px(700.0)));
}

/// The place on the display, and that the window is in reach there, whatever the file says.
#[gpui::test]
fn a_window_opens_where_it_was_and_always_in_reach(cx: &mut TestAppContext) {
    let open_at = |bounds: Value, same: bool| {
        let (_folder, file) = file();
        let app = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            let display = if same { display(cx) } else { "gone".into() };
            let layouts = json!({ "window:main": { "bounds": bounds, "display": display } });
            std::fs::write(&file, json!({ "version": 1, "values": layouts }).to_string()).unwrap();
            layout::start_with(Some(file), cx);
        });
        drop(app.update(|cx| layout::show_window("main", SIZES, cx, |_, cx| cx.new(|cx| Text(cx.focus_handle())))));
        app.run_until_parked();
        let window = app.read(|cx| windows::get("main", cx)).unwrap();
        app.clone().update_window(window, |_, window, _| window.window_bounds()).unwrap()
    };
    let at = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)));
    let saved = |x: f64| json!({ "x": x, "y": 120.0, "width": 800.0, "height": 500.0 });
    assert_eq!(open_at(saved(300.0), true), WindowBounds::Windowed(at(300.0, 120.0, 800.0, 500.0)));
    // The display is 1920 wide.
    assert_eq!(
        open_at(saved(5000.0), true),
        WindowBounds::Windowed(at(1120.0, 120.0, 800.0, 500.0))
    );
    let first = open_at(json!("nonsense"), true);
    assert_eq!(first.get_bounds().size, gpui::size(px(900.0), px(600.0)));
    assert_eq!(open_at(saved(300.0), false), first);
}

/// Two windows of one kind are remembered apart: where they were, and how their panels stood.
#[gpui::test]
fn two_windows_of_one_kind_keep_their_places_apart(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    let second = run.another("main-2");
    for (run, width) in [(&run, 700.0), (&second, 800.0)] {
        run.page.resize(width, 500.0);
    }
    second.hide();
    run.quit();
    let first = Run::new(cx, &file);
    let second = first.another("main-2");
    let widths = [&first, &second].map(|run| f32::from(run.page.frame().size.width));
    assert_eq!(widths, [700.0, 800.0]);
    assert_eq!([first.is_hidden(), second.is_hidden()], [false, true]);
}

/// Nothing is made to fit: two windows could get one name then.
#[test]
fn a_name_that_the_file_cant_hold_is_refused_with_words() {
    let long = "n".repeat(41);
    for wrong in ["", "Main", "my notes", "panels:main", "a/b", "b\u{fc}ro", &long] {
        let why = layout::Name::new(wrong).expect_err(wrong).to_string();
        assert!(why.contains(&format!("{wrong:?}")) && why.contains("a-z"), "{why}");
    }
    for right in ["main", "main-2", "a.b_c", &long[1..]] {
        assert_eq!(layout::Name::new(right).expect(right).as_str(), right);
    }
}

#[gpui::test]
fn a_file_that_cant_be_read_gives_the_first_look(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    std::fs::write(&file, "{ not json").unwrap();
    let run = Run::new(cx, &file);
    assert!(!run.is_hidden());
    run.hide();
    run.quit();
    assert!(Run::new(cx, &file).is_hidden());
}

/// As after a power cut. What is left of the file is kept beside the new one.
#[gpui::test]
fn a_file_that_ends_in_the_middle_gives_the_first_look(cx: &mut TestAppContext) {
    let (_folder, whole) = file();
    let run = Run::new(cx, &whole);
    run.hide();
    run.quit();
    let (_kept, file) = file();
    let text = std::fs::read(&whole).unwrap();
    std::fs::write(&file, &text[..text.len() / 2]).unwrap();
    let run = Run::new(cx, &file);
    assert!(!run.is_hidden());
    run.hide();
    run.quit();
    let mut beside = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().path());
    let kept = beside
        .find(|path| path.to_string_lossy().contains(".corrupt-"))
        .expect("the file was kept");
    assert_eq!(std::fs::read(kept).unwrap(), &text[..text.len() / 2]);
}

/// The file is whole, but the arrangement in it is one of an older form, or can't be used.
#[gpui::test]
fn an_arrangement_of_an_older_form_gives_the_first_one_and_is_kept(cx: &mut TestAppContext) {
    for (part, bad) in [("version", json!(1)), ("dock", json!([]))] {
        let (_folder, file) = file();
        let run = Run::new(cx, &file);
        run.hide();
        run.quit();
        let mut all = stored(&file);
        let arrangement = all.pointer_mut("/values/panels:main").unwrap();
        arrangement[part] = bad;
        let before = arrangement.clone();
        std::fs::write(&file, all.to_string()).unwrap();
        let run = Run::new(cx, &file);
        assert!(!run.is_hidden(), "{part}");
        run.hide();
        run.quit();
        assert_eq!(stored(&file).pointer("/values/unread:panels:main"), Some(&before), "{part}");
        assert!(Run::new(cx, &file).is_hidden(), "{part}");
    }
}

/// Another program's form comes twice, with something else in it. Both stay, for text may be in either; the same one again adds nothing.
#[gpui::test]
fn arrangements_that_cant_be_used_stay_beside_each_other(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    Run::new(cx, &file).quit();
    let arrangement = |text: &str| json!({ "version": 99, "text": text });
    for text in ["first", "second", "first"] {
        let mut all = stored(&file);
        *all.pointer_mut("/values/panels:main").unwrap() = arrangement(text);
        std::fs::write(&file, all.to_string()).unwrap();
        Run::new(cx, &file).quit();
    }
    let all = stored(&file);
    let aside = ["", ":2", ":3"].map(|n| all.pointer(&format!("/values/unread:panels:main{n}")).cloned());
    assert_eq!(aside, [Some(arrangement("first")), Some(arrangement("second")), None]);
}

/// The program of today doesn't have one of its panels. The rest is used, and the whole stays for the program that has it.
#[gpui::test]
fn an_arrangement_with_a_foreign_panel_is_used_and_kept(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    run.hide();
    run.quit();
    let text = std::fs::read_to_string(&file).unwrap().replace("sample.two", "sample.gone");
    std::fs::write(&file, &text).unwrap();
    let before = stored(&file).pointer("/values/panels:main").cloned();
    assert!(before.as_ref().is_some_and(|b| b.to_string().contains("sample.gone")));
    for _ in 0..2 {
        // The second start finds nothing foreign any more, and the first one's word stays.
        let run = Run::new(cx, &file);
        assert!(run.is_hidden());
        run.quit();
        assert_eq!(stored(&file).pointer("/values/unread:panels:main"), before.as_ref());
    }
}

/// Counts the clicks on it.
struct Counter(FocusHandle, u32);

impl Render for Counter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let click = cx.listener(|counter, _, _, cx| {
            counter.1 += 1;
            cx.notify();
        });
        div().size_full().track_focus(&self.0).on_mouse_down(MouseButton::Left, click)
    }
}

impl Focusable for Counter {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Content for Counter {
    fn save(&self, _: &App) -> Value {
        json!({ "clicks": self.1 })
    }

    /// Clicks are no text.
    fn typed(&self, _: &App) -> Typed {
        Typed::Nothing
    }
}

/// Each click on it types an "x".
struct Memo {
    text: String,
    in_file: bool,
    focus: FocusHandle,
}

impl Render for Memo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let click = cx.listener(|memo, _, _, cx| {
            memo.text.push('x');
            cx.notify();
        });
        let name = format!("memo-{}", self.text);
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, click)
            .child(div().debug_selector(move || name).child("memo"))
    }
}

impl Focusable for Memo {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Content for Memo {
    fn typed(&self, _: &App) -> Typed {
        match (self.text.is_empty(), self.in_file) {
            (true, _) => Typed::Nothing,
            (false, true) => Typed::Unsaved(self.text.clone()),
            (false, false) => Typed::OnlyHere(self.text.clone()),
        }
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        self.text.clear();
        cx.notify();
    }
}

/// In safe mode there is no file. So the person is asked before the panel closes, and before the program ends.
#[gpui::test]
fn text_that_no_file_keeps_is_asked_about(cx: &mut TestAppContext) {
    let run = Run::with(cx, None);
    run.write_memo();
    run.act(|dock, window, cx| dock.put("sample.memo", Place::Closed, window, cx));
    run.dialog().expect("it closes").press("escape");
    run.cx.run_until_parked();
    assert!(run.page.shows("memo-x"));
    let ended = run.end();
    run.dialog().expect("the program ends").press("escape");
    run.cx.run_until_parked();
    assert!(!ended.get() && run.page.shows("memo-x"));
    let ended = run.end();
    run.dialog().expect("the program ends").click("discard-panels");
    run.cx.run_until_parked();
    assert!(ended.get());
}

/// The window closes, and the program goes on or not. The text is not in the file any more, and the panel is.
#[gpui::test]
fn the_x_of_the_window_discards_in_the_file_too(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    run.act(|dock, window, cx| dock.show("sample.letter", window, cx));
    run.page.click("memo-");
    run.wait(1000);
    assert!(stored(&file).to_string().contains("\"typed\":\"x\""));
    assert!(!run.page.click_close());
    run.dialog().expect("it is unsaved").click("discard-panels");
    run.wait(1000);
    assert!(!run.cx.windows().contains(&run.page.window()));
    let now = stored(&file).to_string();
    assert!(now.contains("sample.letter") && !now.contains("\"typed\":\"x\""), "{now}");
}

/// The person discards the text, and then the last work of the program fails, so the program stays. The text is still there, in the panel
/// and in the file. Only when the program really ends it is gone from both.
#[gpui::test]
fn an_end_that_is_called_off_discards_nothing(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    run.act(|dock, window, cx| dock.show("sample.letter", window, cx));
    run.page.click("memo-");
    let fails = Rc::new(Cell::new(true));
    let work = fails.clone();
    run.cx.clone().update(|cx| {
        windows::before_end("the agent", cx, move |_, _| windows::LastWork {
            // clock: data — the limit runs on GPUI's clock, which only the test moves on
            limit: Duration::from_secs(5),
            task: gpui::Task::ready(if work.get() {
                Err(anyhow::anyhow!("it runs on"))
            } else {
                Ok(windows::Ended::Everything)
            }),
            must_end: true,
            if_stays: None,
            if_ends: None,
        });
    });
    for stays in [true, false] {
        fails.set(stays);
        let ended = run.end();
        run.dialog().expect("it is unsaved").click("discard-panels");
        run.cx.run_until_parked();
        assert_eq!(ended.get(), !stays);
        run.wait(1000);
        assert_eq!(run.page.shows("memo-x"), stays);
        assert_eq!(stored(&file).to_string().contains("\"typed\":\"x\""), stays);
    }
}

/// A crash comes without a warning. So what is in a panel is stored after the last change, and also while the changes go on.
#[gpui::test]
fn what_changes_in_a_panel_is_stored_soon(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    let clicks = |n: u32| stored(&file).to_string().contains(&format!("\"clicks\":{n}}}"));
    run.wait(1000);
    assert!(clicks(0));
    let two = || {
        run.page.click("panel-sample.two");
    };
    two();
    run.wait(200);
    assert!(clicks(0), "it waits for the next change");
    run.wait(200);
    assert!(clicks(1));
    for _ in 0..20 {
        two();
        run.wait(200);
    }
    assert!(!clicks(1) && !clicks(21), "it is stored while the changes go on");
}

/// A run that can't write any more: a file has the name of its folder.
fn blocked(cx: &TestAppContext, folder: &Path) -> (Run, PathBuf, PathBuf) {
    let config = folder.join("config");
    std::fs::create_dir(&config).unwrap();
    let file = config.join("layout.json");
    let run = Run::new(cx, &file);
    run.wait(1000);
    std::fs::remove_dir_all(&config).unwrap();
    std::fs::write(&config, "in the way").unwrap();
    run.hide();
    (run, file, config)
}

fn clear(config: &Path) {
    std::fs::remove_file(config).unwrap();
    std::fs::create_dir(config).unwrap();
}

#[gpui::test]
fn a_write_that_failed_is_tried_again(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (run, file, config) = blocked(cx, folder.path());
    run.wait(1000);
    clear(&config);
    run.wait(20_000);
    assert!(!file.exists());
    // Nothing changes, and it is stored all the same.
    run.wait(20_000);
    assert!(stored(&file).to_string().contains("hidden"));
    assert!(run.dialog().is_none());
}

#[gpui::test]
fn a_write_that_failed_is_tried_again_at_the_end(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (run, file, config) = blocked(cx, folder.path());
    run.wait(1000);
    clear(&config);
    let ended = run.end();
    assert!(ended.get() && stored(&file).to_string().contains("hidden"));
}

#[gpui::test]
fn the_person_learns_that_nothing_is_stored(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (run, file, config) = blocked(cx, folder.path());
    run.wait(1000);
    assert!(run.dialog().is_none(), "the first time it may go by");
    run.wait(31_000);
    run.dialog().unwrap().press("escape");
    run.wait(31_000);
    assert!(run.dialog().is_none(), "it is said once");
    // At the end the person decides.
    let ended = run.end();
    run.dialog().unwrap().press("escape");
    assert!(!ended.get());
    let ended = run.end();
    clear(&config);
    run.dialog().unwrap().click("again");
    run.cx.run_until_parked();
    assert!(ended.get() && file.exists());
}

/// Another program is in front, and the main window waits for a dialog already.
#[gpui::test]
fn the_end_asks_over_an_open_dialog(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (run, ..) = blocked(cx, folder.path());
    run.wait(1000);
    run.wait(31_000);
    let said = run.dialog().unwrap();
    let ended = run.end();
    assert!(!ended.get());
    let window = run.cx.read(|cx| dialogs::blocking(said.window().window_id(), cx)).unwrap();
    Page::new("question at the end", window, &run.cx).click("quit");
    run.cx.run_until_parked();
    assert!(ended.get());
    said.press("escape");
    run.cx.run_until_parked();
}

#[gpui::test]
fn the_person_may_quit_without_what_cant_be_stored(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let (run, ..) = blocked(cx, folder.path());
    let ended = run.end();
    run.dialog().unwrap().click("quit");
    run.cx.run_until_parked();
    assert!(ended.get());
}

#[gpui::test]
fn a_window_of_the_least_height_keeps_it(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = Run::new(cx, &file);
    run.page.resize(400.0, 300.0);
    run.quit();
    assert_eq!(Run::new(cx, &file).page.frame().size, gpui::size(px(400.0), px(300.0)));
}

#[gpui::test]
fn a_choice_on_a_page_is_there_at_once_and_in_the_next_run(cx: &mut TestAppContext) {
    let (_folder, file) = file();
    let run = |cx: &TestAppContext| {
        let file = file.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| layout::start_with(Some(file), cx));
        cx.executor().allow_parking();
        cx
    };
    let first = run(cx);
    let view = |cx: &TestAppContext| cx.read(|cx| layout::remembered("view", cx).map(|v| v["each"].clone()));
    assert_eq!(view(&first), None);
    first.update(|cx| layout::remember("view", json!({"each": true}).as_object().unwrap().clone(), cx));
    assert_eq!(view(&first), Some(json!(true)));
    first.executor().advance_clock(Duration::from_secs(1));
    first.run_until_parked();
    assert_eq!(view(&run(cx)), Some(json!(true)));
}
