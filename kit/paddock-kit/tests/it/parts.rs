use gpui::button::{Button, IconButton, Kind};
use gpui::component::IconName;
use gpui::path::path;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Density, Look, Theme};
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
    page.click_off("off");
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

/// Two rows of buttons with icons, close together as in a table. Counts the clicks on each.
#[derive(Default)]
struct Icons([usize; 6]);

impl Render for Icons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |ids: [usize; 3]| {
            let icon = |id: usize| {
                IconButton::new(("icon", id), IconName::Close, "Remove the widget from the list")
                    .on_click(cx.listener(move |icons, _, _, _| icons.0[id] += 1))
            };
            div().flex().gap(px(4.0)).children(ids.map(icon))
        };
        let rows = div().flex().flex_col().gap(px(8.0));
        div()
            .size_full()
            .p(px(200.0))
            .child(rows.child(row([0, 1, 2])).child(row([3, 4, 5])))
    }
}

/// The name stands at the pointer and may lie over the row below. It goes when the pointer does, and takes no click away.
#[gpui::test]
fn the_name_of_an_icon_shows_and_takes_no_click_away(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let window = super::open(&cx, |_| Icons::default());
    let page = Page::new("icons", window.into(), &cx);
    for one in 0..6 {
        let id = format!("icon-{one}");
        page.point_at(&id, 0.0, 0.0);
        cx.executor().advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        assert!(page.shows("tip"), "{id} has no name");
        let other = (one + 4) % 6;
        page.click(&format!("icon-{other}"));
        let clicks = window.read_with(&cx, |icons, _| icons.0).unwrap();
        assert_eq!(clicks[other], 1, "{id} shows its name: {clicks:?}");
    }
}

#[gpui::test]
fn a_button_is_as_high_as_the_density_says(cx: &mut TestAppContext) {
    for (density, height) in [(Density::Comfortable, 32.0), (Density::Standard, 32.0), (Density::Compact, 28.0)] {
        let look = Look {
            density,
            ..Look::new(Accent::GRAPHITE)
        };
        let cx = start(cx, look, |_| {});
        let window = super::open(&cx, |_| Parts(0));
        let page = Page::new("parts", window.into(), &cx);
        assert_eq!(page.bounds("on").unwrap().size.height, px(height), "{density:?}");
        page.vanish();
    }
}
