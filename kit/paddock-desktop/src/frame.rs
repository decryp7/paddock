//! What stands around the content of a window: the title bar, and in a main window the activity bar and the status bar.
//!
//! The frame also lays the shield over a window that waits for a dialog, so no window can forget it.

use crate::{dialogs, menus};
use gpui::button::{focus_ring, own_focus};
use gpui::component::tooltip::Tooltip;
use gpui::component::{Icon, IconName, TitleBar};
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowOptions, base, div, px,
};

/// The options of a window that shows a [`Frame`]: the system draws no title bar of its own.
pub fn window_options() -> WindowOptions {
    TitleBar::window_options()
}

/// What stays free before the title. On macOS the window's buttons stand there.
const BEFORE_TITLE: Pixels = if cfg!(target_os = "macos") { px(80.0) } else { px(12.0) };
/// The width of the window's buttons at the end of the bar: three of GPUI Kit's on Windows. On Linux the desktop decides which ones there
/// are, so the title may stand beside the middle there.
const CONTROLS: Pixels = if cfg!(windows) { px(3.0 * 34.0) } else { px(0.0) };

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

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
            .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
            .on_click(self.on_click)
    }
}

/// A window's frame. Its content is the children.
#[derive(IntoElement)]
pub struct Frame {
    title: SharedString,
    controls: bool,
    menu: bool,
    title_end: Vec<AnyElement>,
    activities: Vec<Activity>,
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
            activities: Vec::new(),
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
        self.menu = true;
        self
    }

    /// Something small at the end of the title bar.
    pub fn title_end(mut self, element: impl IntoElement) -> Self {
        self.title_end.push(element.into_any_element());
        self
    }

    /// The program's places, from top to bottom. Without any there is no activity bar.
    pub fn activities(mut self, activities: impl IntoIterator<Item = Activity>) -> Self {
        self.activities.extend(activities);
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
        let menu = (self.menu && !cfg!(target_os = "macos")).then(|| menus::bar(window, cx)).flatten();
        let shield = dialogs::shield(window, cx);
        let activities: Vec<_> = self.activities.into_iter().map(|a| a.render(window, cx)).collect();
        let t = Theme::get(cx);
        let c = &t.colors;
        // The room beside the title is shared out so that the title stands in the middle of the window. A long title first takes the free
        // room on its left, then loses its end.
        let right = if self.controls { CONTROLS } else { px(0.0) };
        let start = div().flex_grow(1.0).flex_shrink(1.0).flex_basis(right).min_w(BEFORE_TITLE).h_full();
        let start = start.children(menu.map(|menu| div().size_full().pl(BEFORE_TITLE).child(menu)));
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
            .debug_selector(|| "window-title".into())
            .child(self.title);
        let title_bar = TitleBar::new()
            .window_controls(self.controls)
            .h(t.layout.title_bar_height)
            .pl(px(0.0))
            // GPUI Kit's bar never gets narrower than its content. This row asks for nothing and takes what is there.
            .child(
                div()
                    .w(px(0.0))
                    .flex_grow(1.0)
                    .flex()
                    .items_center()
                    .child(start)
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
        let content = div().flex_1().h_full().min_w(px(0.0)).children(self.children);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(t.text.body.size)
            .child(title_bar)
            .child(div().flex().flex_1().min_h(px(0.0)).children(activity_bar).child(content))
            .children(status_bar)
            .children(shield)
    }
}
