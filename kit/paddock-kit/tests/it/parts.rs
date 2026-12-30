use gpui::button::{Button, Kind};
use gpui::path::path;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look, Theme};
use gpui::{App, AppContext, Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, WindowOptions, div, px};

/// Counts the clicks on its buttons.
struct Parts(usize);

impl Render for Parts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id, off| {
            Button::new(id, Kind::Ordinary, id)
                .off(off)
                .on_click(cx.listener(|parts, _, _, _| parts.0 += 1))
        };
        let (on, off) = (button("on", false), button("off", true));
        div().size_full().child(on).child(off).child(path("path", "a/long/path/file.txt"))
    }
}

#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn open(cx: &mut App) {
    cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Parts(0))).detach();
}

#[gpui::test]
fn a_button_that_is_off_does_nothing_and_a_path_shows_itself_whole(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    cx.update(open);
    cx.run_until_parked();
    let window = cx.windows()[0];
    let page = Page::new("parts", window, &cx);
    let clicks = || window.downcast::<Parts>().unwrap().read_with(&cx, |p, _| p.0).unwrap();
    page.click("off");
    assert_eq!(clicks(), 0);
    page.click("on");
    assert_eq!(clicks(), 1);
    // The focus is on the button now. Its ring shows with the keyboard only, with a gap of two pixels.
    assert!(!page.shows("focus-ring"));
    page.press("enter").press("space");
    assert_eq!(clicks(), 3);
    let (button, ring) = (page.bounds("on").unwrap(), page.bounds("focus-ring").unwrap());
    assert_eq!(ring, button.dilate(px(4.0)));
    assert_eq!(
        page.bounds("on").unwrap().size.height,
        cx.read(|cx| Theme::get(cx).density.button_height)
    );

    assert!(!page.shows("whole-path"));
    page.point_at("a/long/path/file.txt", 0.0, 0.0);
    cx.executor().advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert!(page.shows("whole-path"));
}
