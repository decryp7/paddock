use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look, Theme};
use gpui::{AppContext, Context, IntoElement, Render, TestAppContext, Window};
use paddock_desktop::frame::{Activity, Frame, window_options};
use paddock_desktop::windows;
use std::cell::Cell;
use std::rc::Rc;

type Place = Rc<Cell<&'static str>>;

struct Main(Place);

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
    assert_eq!(first.size.width, layout.activity_bar_width - gpui::px(1.0));
    assert!(title.bottom() <= layout.title_bar_height, "{title:?}");
}
