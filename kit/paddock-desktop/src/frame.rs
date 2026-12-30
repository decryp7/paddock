//! What stands around the content of a window: the title bar, and in a main window the activity bar and the status bar.
//!
//! The frame also lays the shield over a window that waits for a dialog, so no window can forget it.

use crate::dialogs;
use gpui::button::{focus_ring, own_focus};
use gpui::component::tooltip::Tooltip;
use gpui::component::{Icon, IconName, TitleBar};
use gpui::prelude::FluentBuilder;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowOptions, base, div, px,
};

/// The options of a window that shows a [`Frame`]: the system draws no title bar of its own.
pub fn window_options() -> WindowOptions {
    TitleBar::window_options()
}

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
            .text_color(if self.chosen { c.text } else { c.text_muted })
            .hover(|s| s.bg(c.hover).text_color(c.text))
            .active(|s| s.bg(c.pressed))
            .track_focus(&focus)
            // Not by its colour alone: the line at the edge too.
            .when(self.chosen, |b| {
                let line = div().absolute().left_0().top(t.space.s2).bottom(t.space.s2).w(px(2.0));
                b.child(line.rounded(t.radius.pill).bg(t.accent.text))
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
        let shield = dialogs::shield(window, cx);
        let activities: Vec<_> = self.activities.into_iter().map(|a| a.render(window, cx)).collect();
        let t = Theme::get(cx);
        let c = &t.colors;
        let title = div()
            .flex_1()
            .min_w(px(0.0))
            .truncate()
            .text_center()
            .text_size(t.text.body.size)
            .text_color(c.text_muted)
            .debug_selector(|| "window-title".into())
            .child(self.title);
        let title_bar = TitleBar::new()
            .window_controls(self.controls)
            .h(t.layout.title_bar_height)
            .child(title)
            .child(div().flex().items_center().gap(t.space.s1).pr(t.space.s2).children(self.title_end));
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
