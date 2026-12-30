//! What is drawn of the parts.

use super::{Health, words};
use crate::above::{self, Above};
use gpui::button::{Button, Kind};
use gpui::component::{Icon, IconName};
use gpui::font::MONO;
use gpui::number::Region;
use gpui::prelude::FluentBuilder;
use gpui::text::t;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use jiff::tz::TimeZone;
use paddock_health::{ServiceHealth, ServiceState};
use std::collections::HashSet;

fn face(state: ServiceState, theme: &Theme) -> (IconName, Hsla) {
    let c = &theme.colors;
    match state {
        ServiceState::Ok => (IconName::CircleCheck, c.success),
        ServiceState::Starting | ServiceState::Repairing => (IconName::LoaderCircle, c.info),
        ServiceState::Degraded => (IconName::TriangleAlert, c.warning),
        ServiceState::Down => (IconName::CircleX, c.danger),
        ServiceState::Quarantined => (IconName::Ban, c.danger),
    }
}

/// The parts whose technical details are shown.
type Details = HashSet<String>;

/// One part: its name and state, why, what brings it back.
fn row<V: 'static>(
    health: &Entity<Health>,
    service: &ServiceHealth,
    details: &Details,
    mine: fn(&mut V) -> &mut Details,
    cx: &Context<V>,
) -> AnyElement {
    let theme = *Theme::get(cx);
    let (c, space, text) = (theme.colors, theme.space, theme.text);
    let all = health.read(cx);
    let id = service.service.clone();
    let name = |part: &str| SharedString::from(format!("health-{part}-{id}"));
    let (icon, color) = face(service.state, &theme);
    let (label, state) = (words::name(&service.label), words::state(service, all.program.words));
    let cause = service.cause.as_ref().filter(|_| service.state != ServiceState::Ok);
    let refused = all.refused.get(&id);
    let mut buttons = Vec::new();
    if let Some(action) = all.repairs(service) {
        let (health, id) = (health.clone(), id.clone());
        let button = Button::new(name("repair"), Kind::Ordinary, words::repair(action, &service.label));
        buttons.push(button.on_click(move |_, _, cx| {
            health.update(cx, |health, cx| health.repair(&id, cx));
        }));
    }
    if let (Some(cap), Some(raise)) = (cause.and_then(|c| c.raise_cap.clone()), all.program.raise.clone()) {
        let button = Button::new(name("raise"), Kind::Ordinary, t("health-raise"));
        buttons.push(button.on_click(move |_, _, cx| raise(&cap, cx)));
    }
    let detail = cause.and_then(|c| c.detail.clone());
    let shown = details.contains(&id);
    if detail.is_some() {
        let words = if shown { t("health-details-hide") } else { t("health-details") };
        let id = id.clone();
        buttons.push(
            Button::new(name("details"), Kind::Quiet, words).on_click(cx.listener(move |view, _, _, cx| {
                let details = mine(view);
                if !details.remove(&id) {
                    details.insert(id.clone());
                }
                cx.notify();
            })),
        );
    }
    let line = |text: String, color: Hsla| {
        let selector = text.clone();
        div().debug_selector(move || selector).text_color(color).child(text)
    };
    let words = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .gap(space.s1)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(space.s2)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                .child(div().debug_selector(|| name("state").to_string()).text_color(color).child(state)),
        )
        .children(cause.map(|c| line(c.message.clone(), theme.colors.text)))
        .children(cause.and_then(|cause| cause.hint.clone()).map(|hint| line(hint, c.text_muted)))
        .children(refused.map(|why| line(t("health-refused").replace("{why}", why), c.danger)))
        .when(!buttons.is_empty(), |d| {
            d.child(div().flex().flex_wrap().gap(space.s2).pt(space.s1).children(buttons))
        })
        .children(detail.filter(|_| shown).map(|detail| {
            div()
                .debug_selector(|| name("detail").to_string())
                .p(space.s2)
                .rounded(theme.radius.control)
                .bg(c.surface_2)
                .font_family(MONO)
                .text_size(text.label.size)
                .text_color(c.text_muted)
                .child(detail)
        }));
    div()
        .id(name("row"))
        .debug_selector(|| name("row").to_string())
        .flex()
        .flex_none()
        .items_start()
        .gap(space.s2)
        .py(space.s2)
        .text_size(text.body.size)
        .line_height(text.body.line)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(text.body.line)
                .child(Icon::new(icon).size(theme.layout.widget_grip_clear).text_color(color)),
        )
        .child(words)
        .into_any_element()
}

/// Parts below each other, with a line between two.
fn rows<'a, V: 'static>(
    health: &Entity<Health>,
    services: impl Iterator<Item = &'a ServiceHealth>,
    details: &Details,
    mine: fn(&mut V) -> &mut Details,
    cx: &Context<V>,
) -> Div {
    let line = Theme::get(cx).colors.hairline;
    div().children(services.enumerate().map(|(place, service)| {
        div()
            .when(place > 0, |d| d.border_t_1().border_color(line))
            .child(row(health, service, details, mine, cx))
    }))
}

/// "Ask again", which can't be pressed while an answer is on its way.
fn ask(health: &Entity<Health>, cx: &App) -> Button {
    let (again, waits) = (health.clone(), health.read(cx).asking.is_some());
    let button = Button::new("health-ask", Kind::Ordinary, t("health-ask")).off(waits);
    button.on_click(move |_, _, cx| again.update(cx, |health, cx| health.ask(cx)))
}

/// Why nothing newer is known.
fn missing(why: &SharedString, cx: &App) -> AnyElement {
    let theme = Theme::get(cx);
    let title = t("health-missing");
    div()
        .id("health-missing")
        .debug_selector(|| "health-missing".into())
        .flex()
        .items_start()
        .gap(theme.space.s2)
        .child(
            div().flex().flex_none().items_center().h(theme.text.body.line).child(
                Icon::new(IconName::TriangleAlert)
                    .size(theme.layout.widget_grip_clear)
                    .text_color(theme.colors.warning),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(title)
                .child(div().text_color(theme.colors.text_muted).child(why.clone())),
        )
        .into_any_element()
}

/// Every part and how it stands, for a place in the program's window.
pub struct List {
    health: Entity<Health>,
    details: Details,
    zone: TimeZone,
    scroll: ScrollHandle,
}

impl List {
    /// The list, with its times in the time zone of this computer.
    pub fn new(health: &Entity<Health>, cx: &mut Context<Self>) -> Self {
        cx.observe(health, |_, _, cx| cx.notify()).detach();
        Self {
            health: health.clone(),
            details: Details::new(),
            zone: TimeZone::system(),
            scroll: ScrollHandle::new(),
        }
    }

    /// The same in another time zone.
    pub fn in_zone(mut self, zone: TimeZone) -> Self {
        self.zone = zone;
        self
    }
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let health = self.health.read(cx);
        let body = match &health.known {
            None if health.missing.is_some() => div().into_any_element(),
            None => {
                let block = |width: f32| {
                    let block = div().h(theme.text.body.size).w(relative(width));
                    block.rounded(theme.radius.control).bg(theme.colors.skeleton)
                };
                div()
                    .id("health-waiting")
                    .debug_selector(|| "health-waiting".into())
                    .flex()
                    .flex_col()
                    .gap(theme.space.s2)
                    .children([0.4, 0.8, 0.6].map(block))
                    .into_any_element()
            }
            Some((known, _)) if known.services.is_empty() => div().child(t("health-none")).into_any_element(),
            Some((known, _)) => rows(
                &self.health,
                known.services.iter(),
                &self.details,
                |list: &mut Self| &mut list.details,
                cx,
            )
            .id("health")
            .into_any_element(),
        };
        let head = health.known.as_ref().map(|(_, at)| {
            let faults = words::line(health.faults(), health.program.words);
            let faults = faults.map_or_else(|| t("health-all-ok").to_string(), |(_, line)| line);
            let at = at.map(|at| Region::get(cx).date_time(at.to_zoned(self.zone.clone()).datetime()));
            let at = at.map(|at| t("health-as-of").replace("{when}", &at));
            let head = [Some(faults), at].into_iter().flatten().collect::<Vec<_>>().join(". ");
            let said = head.clone();
            div()
                .debug_selector(move || said)
                .text_size(theme.text.label.size)
                .text_color(theme.colors.text_muted)
                .child(head)
        });
        let above = div().flex().flex_col().flex_1().min_w(px(0.0)).gap(theme.space.s1);
        let above = above.children(health.missing.as_ref().map(|why| missing(why, cx))).children(head);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(theme.space.s2)
            .text_size(theme.text.body.size)
            .line_height(theme.text.body.line)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme.space.s2)
                    .child(above)
                    .child(ask(&self.health, cx)),
            )
            .child(
                div()
                    .id("health-rows")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(body),
            )
    }
}

/// What is wrong, for the status bar. While nothing is, it shows nothing. A click shows why, and what to do.
pub struct Status {
    health: Entity<Health>,
    above: Above,
    details: Details,
}

impl Status {
    /// Make one for each window.
    pub fn new(health: &Entity<Health>, cx: &mut Context<Self>) -> Self {
        cx.observe(health, |status, health, cx| {
            // Nothing is wrong any more, so the next fault doesn't open the panel by itself.
            if health.read(cx).faults().next().is_none() && health.read(cx).missing.is_none() {
                status.above.close();
            }
            cx.notify();
        })
        .detach();
        Self {
            health: health.clone(),
            above: Above::new("health-status", cx),
            details: Details::new(),
        }
    }
}

impl Render for Status {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *Theme::get(cx);
        let c = theme.colors;
        let health = self.health.read(cx);
        let line = words::line(health.faults(), health.program.words);
        let (count, says, icon, color) = match (line, &health.missing) {
            (Some((count, line)), _) => {
                let open = health.faults().find(|s| s.state != ServiceState::Repairing);
                let one = open.or_else(|| health.faults().next()).filter(|_| count == 1);
                let (icon, color) = one.map_or((IconName::TriangleAlert, c.danger), |one| face(one.state, &theme));
                (Some(count), line, icon, color)
            }
            // Not to know is no fault.
            (None, Some(_)) => (None, t("health-missing").into(), IconName::Info, c.text_muted),
            (None, None) => return div(),
        };
        let short = match count {
            None => t("health-list").into(),
            Some(n) => t("health-count").replace("{count}", &n.to_string()),
        };
        let shown = if above::is_narrow(window) { short } else { says.clone() };
        let face = div()
            .flex()
            .items_center()
            .gap(theme.space.s1)
            .text_color(color)
            .line_height(theme.text.label.line)
            .child(Icon::new(icon).size(px(14.0)))
            .child(div().max_w(px(320.0)).truncate().child(shown));
        let inside = self.above.is_open().then(|| {
            let rows = rows(
                &self.health,
                health.faults(),
                &self.details,
                |status: &mut Self| &mut status.details,
                cx,
            );
            div()
                .id("health-above")
                .min_h(px(0.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(theme.space.s2)
                .children(health.missing.as_ref().map(|why| missing(why, cx)))
                .children(health.missing.is_some().then(|| div().flex().child(ask(&self.health, cx))))
                .child(rows)
                .into_any_element()
        });
        self.above
            .draw(face, says, inside, |status: &mut Self| &mut status.above, window, cx)
    }
}
