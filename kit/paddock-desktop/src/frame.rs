//! What stands around the content of a window: the title bar, and in a main window the activity bar or the sidebar, and the status bar.
//!
//! The frame also lays the shield over a window that waits for a dialog, so no window can forget it.

use crate::app::Program;
use crate::sidebar::{self, Sidebar};
use crate::{dialogs, menus, notices, palette, windows};
use gpui::base::ElementExt;
use gpui::button::{focus_ring, own_focus};
use gpui::component::{Icon, IconName, TitleBar};
use gpui::prelude::FluentBuilder;
use gpui::press::Clicks;
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, WindowOptions, base, div, px,
};

/// The options of a window that shows a [`Frame`]: the system draws no title bar of its own.
pub fn window_options() -> WindowOptions {
    TitleBar::window_options()
}

/// What stays free before the title. On macOS the window's buttons stand there.
const BEFORE_TITLE: Pixels = if cfg!(target_os = "macos") { px(80.0) } else { px(12.0) };
/// The room for the button of the sidebar, which stands there too.
const SIDEBAR_BUTTON: Pixels = px(32.0);
/// The width of the window's buttons at the end of the bar: three of GPUI Kit's on Windows. On Linux the desktop decides which ones there
/// are, so the title may stand beside the middle there.
const CONTROLS: Pixels = if cfg!(windows) { px(3.0 * 34.0) } else { px(0.0) };

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type OnPress = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// One place of the program in the activity bar, such as "Files".
pub struct Activity {
    id: ElementId,
    icon: IconName,
    name: SharedString,
    chosen: bool,
    on_click: OnClick,
}

impl Activity {
    /// A place with its icon. `name` stands in the tooltip.
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        name: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            name: name.into(),
            chosen: false,
            on_click: Box::new(on_click),
        }
    }

    /// Whether the window shows this place now.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }

    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let focus = own_focus(&self.id, window, cx);
        // Inside: the bar has no room beside its places.
        let ring = focus_ring(&focus, px(-2.0), window, cx);
        let t = Theme::get(cx);
        let (c, name) = (t.colors, self.name);
        base::Button::new(self.id)
            .accessibility_label(name.clone())
            .relative()
            .flex_none()
            .w_full()
            .h(t.layout.activity_bar_width)
            .text_color(if self.chosen { t.accent.text } else { c.text_muted })
            .when(!self.chosen, |b| {
                b.hover(|s| s.bg(c.hover).text_color(c.text)).active(|s| s.bg(c.pressed))
            })
            .track_focus(&focus)
            // Not by its colour alone: the line at the edge too.
            .when(self.chosen, |b| {
                let line = div().absolute().left_0().top(t.space.s2).bottom(t.space.s2).w(px(2.0));
                b.bg(t.accent.tint).child(line.rounded(t.radius.pill).bg(t.accent.text))
            })
            .child(Icon::new(self.icon).size(px(20.0)))
            .children(ring)
            .tooltip(tip(name.clone()))
            .clicks(name, self.on_click)
    }
}

/// A window's frame. Its content is the children.
#[derive(IntoElement)]
pub struct Frame {
    title: SharedString,
    controls: bool,
    menu: bool,
    title_end: Vec<AnyElement>,
    title_press: Option<OnPress>,
    activities: Vec<Activity>,
    sidebar: Option<Entity<Sidebar>>,
    page: Option<SharedString>,
    status: Option<(AnyElement, AnyElement)>,
    children: Vec<AnyElement>,
}

impl Frame {
    /// A frame with this title and nothing else around the content.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            controls: true,
            menu: false,
            title_end: Vec::new(),
            title_press: None,
            activities: Vec::new(),
            sidebar: None,
            page: None,
            status: None,
            children: Vec::new(),
        }
    }

    /// Without the buttons that minimise, enlarge and close, on Windows and Linux: a dialog has buttons that answer.
    pub(crate) fn without_controls(mut self) -> Self {
        self.controls = false;
        self
    }

    /// With the program's menu bar ([`crate::menus`]) in the title bar. On macOS it stands at the top of the screen already.
    pub fn with_menu(mut self) -> Self {
        self.menu = !cfg!(target_os = "macos");
        self
    }

    /// Something small at the end of the title bar.
    pub fn title_end(mut self, element: impl IntoElement) -> Self {
        self.title_end.push(element.into_any_element());
        self
    }

    /// Who hears the button that goes down on the title bar. The system doesn't move the window then.
    pub(crate) fn title_press(mut self, press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.title_press = Some(Box::new(press));
        self
    }

    /// The program's places, from top to bottom. Without any there is no activity bar.
    pub fn activities(mut self, activities: impl IntoIterator<Item = Activity>) -> Self {
        self.activities.extend(activities);
        self
    }

    /// The program's pages with their names, in the place of an activity bar.
    pub fn sidebar(mut self, sidebar: &Entity<Sidebar>) -> Self {
        self.sidebar = Some(sidebar.clone());
        self
    }

    /// The name of the page in view, from the program's list, when that isn't the place that is chosen in its bar. Nobody sees it: a test that
    /// takes a picture compares it with the page that it means.
    pub fn page(mut self, page: impl Into<SharedString>) -> Self {
        self.page = Some(page.into());
        self
    }

    /// The status bar: what it says at its start and at its end.
    pub fn status(mut self, start: impl IntoElement, end: impl IntoElement) -> Self {
        self.status = Some((start.into_any_element(), end.into_any_element()));
        self
    }
}

impl ParentElement for Frame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Frame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        #[cfg(feature = "test-support")]
        {
            let bar = || Some(self.sidebar.as_ref()?.read(cx).chosen().into());
            let activity = || Some(self.activities.iter().find(|a| a.chosen)?.id.to_string().into());
            let page = self.page.clone().or_else(bar).or_else(activity);
            gpui::test_support::shown::says(window.window_handle(), page, cx);
        }
        let right = if self.controls { CONTROLS } else { px(0.0) };
        // A dialog has no commands of its own.
        let palette = self.controls.then(|| palette::draw(self.sidebar.as_ref(), window, cx)).flatten();
        let sidebar = self.sidebar.map(|bar| sidebar::draw(&bar, window, cx));
        let before = if sidebar.is_some() {
            BEFORE_TITLE + SIDEBAR_BUTTON
        } else {
            BEFORE_TITLE
        };
        let menu = self.menu.then(|| menu(before, right, window, cx)).flatten();
        let shield = dialogs::shield(window, cx);
        let base = gpui::focus::base(window, cx);
        // A dialog has room for its question only.
        let notices = notices::area(self.controls, self.status.is_some(), window, cx);
        let activities: Vec<_> = self.activities.into_iter().map(|a| a.render(window, cx)).collect();
        let safe = self.controls && Program::is_safe(cx);
        let title: SharedString = if safe {
            gpui::text::t("frame-safe-mode").replace("{title}", &self.title).into()
        } else {
            self.title
        };
        // A test finds the title by its name, and what is special about it by its words.
        let title_name = if safe { title.clone() } else { "window-title".into() };
        let t = Theme::get(cx);
        let c = &t.colors;
        // The room beside the title is shared out so that the title stands in the middle of the window. A long title first takes the free
        // room on its left, then loses its end. The menu bar is needed more than the title and keeps its width.
        let least = menu.as_ref().map_or(before, |(width, _)| *width);
        let start = div().flex_grow(1.0).flex_shrink(1.0).flex_basis(right).min_w(least).h_full();
        let start = start.children(menu.map(|(_, menu)| menu));
        let (button, beside, over) = sidebar.map_or((None, None, None), |s| (Some(s.button), s.beside, s.over));
        let button = button.map(|button| {
            let place = div().absolute().left(BEFORE_TITLE).top_0().bottom_0();
            place.flex().items_center().child(button)
        });
        let end = div().flex_grow(1.0).flex_basis(px(0.0)).flex().justify_end().child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s1)
                .px(t.space.s2)
                .children(self.title_end),
        );
        let title = div()
            .min_w(px(0.0))
            .truncate()
            .text_size(t.text.body.size)
            .text_color(c.text_muted)
            .debug_selector(move || title_name.to_string())
            .child(title);
        let title_bar = TitleBar::new()
            .window_controls(self.controls)
            // Only Linux asks for it. Without it GPUI Kit's X closes the window past every question.
            .on_close_window(|_, window, cx| windows::ask_to_close(window.window_handle(), cx))
            .h(t.layout.title_bar_height)
            .pl(px(0.0))
            // GPUI Kit's bar never gets narrower than its content. This row asks for nothing and takes what is there.
            .child(
                div()
                    .w(px(0.0))
                    .flex_grow(1.0)
                    .flex()
                    .items_center()
                    .relative()
                    // Below all that stands in the bar, and above what the system takes for it.
                    .children(self.title_press.map(|press| {
                        let all = div().absolute().inset_0().debug_selector(|| "title-bar".into());
                        all.occlude().on_mouse_down(MouseButton::Left, press)
                    }))
                    .child(start)
                    .children(button)
                    .child(title)
                    .child(end),
            );
        let activity_bar = (!activities.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(t.layout.activity_bar_width)
                .h_full()
                .bg(c.surface_1)
                .border_r_1()
                .border_color(c.hairline)
                .children(activities)
        });
        let status_bar = self.status.map(|(start, end)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(t.layout.statusbar_height)
                .px(t.space.s3)
                .bg(c.surface_1)
                .border_t_1()
                .border_color(c.hairline)
                .text_size(t.text.label.size)
                .text_color(c.text_muted)
                .child(start)
                .child(end)
        });
        let content = div().flex_1().h_full().min_w(px(0.0)).child(base).children(self.children);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(t.text.body.size)
            .child(title_bar)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h(px(0.0))
                            .children(activity_bar)
                            .children(beside)
                            .child(content),
                    )
                    .children(status_bar)
                    .children(over),
            )
            .children(palette)
            .children(notices)
            .children(shield)
    }
}

/// The menu bar, and the width that it takes from the title bar: all of it, or what the window has beside its buttons. Then it scrolls.
fn menu(before: Pixels, right: Pixels, window: &mut Window, cx: &mut App) -> Option<(Pixels, AnyElement)> {
    let bar = menus::bar(window, cx)?;
    // What the menus need is known only once they are drawn.
    let needed = window.use_keyed_state("menu-width", cx, |_, _| px(0.0));
    let (wanted, most) = (*needed.read(cx), (window.viewport_size().width - right).max(before));
    let place = div().flex_none().h_full().pl(before).child(bar);
    if wanted > most {
        return Some((most, place.w(most).into_any_element()));
    }
    let place = place.on_prepaint(move |bounds, window, cx| {
        if (bounds.size.width - *needed.read(cx)).abs() > px(0.5) {
            let needed = needed.clone();
            window.defer(cx, move |_, cx| {
                needed.update(cx, |needed, cx| {
                    *needed = bounds.size.width;
                    cx.notify();
                })
            });
        }
    });
    Some((wanted, div().flex().h_full().child(place).into_any_element()))
}

#[cfg(all(test, feature = "test-support"))]
#[expect(clippy::expect_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use crate::menus::{Command, Entry, Menu};
    use crate::windows;
    use gpui::test_support::{Page, start};
    use gpui::theme::{Accent, Look};
    use gpui::{AppContext, Context, Render, TestAppContext};

    struct Main;

    impl Render for Main {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            // With its menu in the window on every system, so that macOS can test it too.
            let mut frame = Frame::new("A title of some length");
            frame.menu = true;
            frame
        }
    }

    #[gpui::test]
    fn the_menu_bar_is_shown_whole_and_the_title_gives_way(cx: &mut TestAppContext) {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let names = ["File", "Edit", "Selection", "View", "Window", "Tools", "Help"];
        let menu = |name: &str| Menu::new(name, name, [Entry::from(Command::new(format!("{name}.one"), "One", |_| {}))]);
        cx.update(|cx| menus::set("Sample", names.map(menu).into(), cx))
            .expect("the menus are right");
        cx.update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Main))));
        cx.run_until_parked();
        let main = Page::new("main window", cx.read(|cx| windows::get("main", cx)).expect("it opened"), &cx);
        for width in [1200.0, 700.0, 640.0] {
            main.resize(width, 400.0);
            let (help, title) = (main.bounds("Help").expect("drawn"), main.bounds("window-title").expect("drawn"));
            assert!(
                help.right() <= title.left() && title.right() <= px(width),
                "{width}: {help:?} {title:?}"
            );
        }
        main.click("Help");
        assert!(main.shows("Help.one"));
        // Even when there is no room for all of it, it stays in the window.
        main.resize(300.0, 400.0);
        assert!(main.shows("File"));
    }
}
