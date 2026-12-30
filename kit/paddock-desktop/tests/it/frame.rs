use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look, Theme};
use gpui::{AppContext, Context, InteractiveElement, IntoElement, Render, Styled, TestAppContext, Window, div, px};
use paddock_desktop::frame::{Activity, Frame, window_options};
use paddock_desktop::windows;
use std::cell::Cell;
use std::rc::Rc;

type Place = Rc<Cell<&'static str>>;

struct Main(Place);

struct Titled(&'static str);

impl Render for Titled {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new(self.0).title_end(div().w(px(60.0)).h_4().debug_selector(|| "title-end".into()))
    }
}

fn titled(title: &'static str, width: f32, cx: &TestAppContext) -> Page {
    cx.update(|cx| drop(windows::show(title, window_options(), cx, move |_, cx| cx.new(|_| Titled(title)))));
    cx.run_until_parked();
    let page = Page::new(title, cx.read(|cx| windows::get(title, cx)).unwrap(), cx);
    page.resize(width, 400.0);
    page
}

#[cfg(not(target_os = "linux"))]
#[gpui::test]
fn the_title_stands_in_the_middle_of_the_window(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let title = titled("Notes", 800.0, &cx).bounds("window-title").unwrap();
    assert!((title.center().x - px(400.0)).abs() <= px(1.0), "{title:?}");
}

#[gpui::test]
fn a_long_title_touches_nothing(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let page = titled("A long title of a window that is much too narrow for all of its words", 400.0, &cx);
    let (title, end) = (page.bounds("window-title").unwrap(), page.bounds("title-end").unwrap());
    let before = if cfg!(target_os = "macos") { px(80.0) } else { px(12.0) };
    assert!(title.left() >= before && title.right() <= end.left(), "{title:?} {end:?}");
    assert!(
        title.size.width > px(100.0) && end.size.width == px(60.0) && end.right() <= px(400.0),
        "{title:?} {end:?}"
    );
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let place = |id, icon| {
            let now = self.0.clone();
            Activity::new(id, icon, id, move |_, window, _| {
                now.set(id);
                window.refresh();
            })
            .chosen(self.0.get() == id)
        };
        Frame::new("Main")
            .activities([place("files", IconName::Folder), place("search", IconName::Search)])
            .status("Ready", self.0.get())
    }
}

#[gpui::test(iterations = 20)]
fn the_activity_bar_changes_the_place(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let place: Place = Rc::new(Cell::new("files"));
    let shown = place.clone();
    cx.update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main(shown)))));
    cx.run_until_parked();
    let main = Page::new("main window", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
    main.click("search");
    assert_eq!(place.get(), "search");
    // Each bar has its height and width from the look.
    let layout = cx.read(|cx| Theme::get(cx).layout);
    let (first, title) = (main.bounds("files").unwrap(), main.bounds("window-title").unwrap());
    assert_eq!(first.origin.y, layout.title_bar_height);
    // One pixel of the bar is its edge.
    assert_eq!(first.size.width, layout.activity_bar_width - px(1.0));
    assert!(title.bottom() <= layout.title_bar_height, "{title:?}");
}
