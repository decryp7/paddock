//! What the person can choose about a widget: the value, how much of the past a graph shows, and when the value gets a warning.

use super::facts::measures;
use super::tiles::DynoTiles;
use dyno_core::widgets::dashboard::Thresholds;
use dyno_core::widgets::{DashboardKind, DashboardWidget, Metric};
use gpui::button::{Button, Kind};
use gpui::component::input::InputState;
use gpui::field::{Choice, Chosen, Entry, Field};
use gpui::theme::Theme;
use gpui::{div, px, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window};
use paddock_desktop::board::Board;
use paddock_desktop::dialogs::{self, Confirm, OwnButtons};
use paddock_widgets::{Edit, PlacementId, Widget};

/// The lengths of a graph, in seconds.
const LENGTHS: [(u32, &str); 4] = [(60, "1 minute"), (300, "5 minutes"), (900, "15 minutes"), (3600, "1 hour")];

/// Shows the options of a widget, over the window that it is in.
pub(super) fn show(board: Entity<Board<DynoTiles>>, id: PlacementId, window: &Window, cx: &mut App) {
    let Some(widget) = board.read(cx).widget(&id).cloned() else {
        return;
    };
    let closed = dialogs::own(window.window_handle(), "Widget options", cx, move |window, cx| {
        cx.new(|cx| Options::new(board, id, widget, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(e) = closed.await {
            log::warn!("the options of a widget could not be shown: {e}");
        }
    })
    .detach();
}

struct Options {
    board: Entity<Board<DynoTiles>>,
    id: PlacementId,
    /// As it is chosen until now, without the limits.
    widget: DashboardWidget,
    metric: Entity<Choice>,
    length: Option<Entity<Choice>>,
    /// The limits of the two warnings, for a widget that shows one value.
    limits: Option<[Entity<InputState>; 2]>,
    wrong: Option<SharedString>,
    /// The agent stores it now.
    saving: bool,
}

/// The metrics that this widget can show: those of its kind, and the one that it has.
pub(super) fn metrics(widget: &DashboardWidget) -> Vec<Metric> {
    let ranked = widget.kind == DashboardKind::TopProcesses;
    // The apps are ranked by one of two values.
    let fits = |m: &Metric| widget.kind.accepts(m) && (!ranked || matches!(m, Metric::CpuTotal | Metric::Memory));
    let mut all: Vec<_> = Metric::CHOICES.into_iter().filter(fits).collect();
    if !all.contains(&widget.metric) {
        all.insert(0, widget.metric.clone());
    }
    all
}

/// A limit as it was typed; an empty field has none.
fn limit(typed: &str) -> Result<Option<f32>, SharedString> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(None);
    }
    let number = typed.replace(',', ".").parse::<f32>().ok().filter(|v| v.is_finite());
    number
        .map(Some)
        .ok_or_else(|| format!("\"{typed}\" is not a number. Type one, such as 80, or nothing.").into())
}

impl Options {
    fn new(board: Entity<Board<DynoTiles>>, id: PlacementId, widget: DashboardWidget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let metrics = metrics(&widget);
        let entry = |value: String, label: String| Entry {
            value,
            label: label.into(),
        };
        let entries = metrics.iter().enumerate().map(|(n, m)| entry(n.to_string(), m.title())).collect();
        let now = metrics.iter().position(|m| *m == widget.metric).unwrap_or(0).to_string();
        let metric = cx.new(|cx| Choice::new(entries, &now, cx));
        cx.subscribe(&metric, move |options, _, Chosen(n): &Chosen, _| {
            if let Some(metric) = n.parse::<usize>().ok().and_then(|n| metrics.get(n)) {
                options.widget.metric = metric.clone();
            }
        })
        .detach();
        let length = (widget.kind == DashboardKind::Graph).then(|| {
            let now = widget.options.range_secs;
            let mut lengths: Vec<_> = LENGTHS.iter().map(|(secs, name)| (*secs, (*name).to_owned())).collect();
            if !lengths.iter().any(|(secs, _)| *secs == now) {
                lengths.push((now, crate::pages::words::duration(now.into())));
                lengths.sort_unstable();
            }
            let entries = lengths.into_iter().map(|(secs, name)| entry(secs.to_string(), name)).collect();
            let length = cx.new(|cx| Choice::new(entries, &now.to_string(), cx));
            cx.subscribe(&length, |options, _, Chosen(secs): &Chosen, _| {
                if let Ok(secs) = secs.parse() {
                    options.widget.options.range_secs = secs;
                }
            })
            .detach();
            length
        });
        let limits = measures(widget.kind).then(|| {
            [widget.thresholds.warning, widget.thresholds.critical].map(|limit| {
                let limit = limit.map(|v| v.to_string()).unwrap_or_default();
                cx.new(|cx| InputState::new(window, cx).default_value(limit))
            })
        });
        Self {
            board,
            id,
            widget,
            metric,
            length,
            limits,
            wrong: None,
            saving: false,
        }
    }

    fn chosen(&self, cx: &App) -> Result<DashboardWidget, SharedString> {
        let mut widget = self.widget.clone();
        if let Some([warning, critical]) = &self.limits {
            widget.thresholds = Thresholds {
                warning: limit(&warning.read(cx).value())?,
                critical: limit(&critical.read(cx).value())?,
            };
        }
        // The engine's own rule; it looks again when it stores the widget.
        widget.validate()?;
        Ok(widget)
    }

    /// The window stays open until it is stored, so that nothing typed is lost.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let widget = match self.chosen(cx) {
            Ok(widget) => widget,
            Err(why) => return self.is_wrong(why, cx),
        };
        let id = self.id.clone();
        let stored = self
            .board
            .update(cx, |board, cx| board.edit_or_why(Edit::Replace { id, widget }, cx));
        (self.saving, self.wrong) = (true, None);
        cx.notify();
        cx.spawn_in(window, async move |options, cx| {
            let stored = stored.await;
            let told = options.update_in(cx, |options, window, cx| match stored {
                Ok(()) => window.remove_window(),
                Err(why) => options.is_wrong(why, cx),
            });
            if told.is_err() {
                log::debug!("the options were closed before the widget was stored");
            }
        })
        .detach();
    }

    fn is_wrong(&mut self, why: SharedString, cx: &mut Context<Self>) {
        (self.saving, self.wrong) = (false, Some(why));
        cx.notify();
    }
}

impl OwnButtons for Options {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let length = self.length.as_ref().map(|c| Field::choice("length", "Time shown", c, cx));
        let limits = self.limits.as_ref().map(|[warning, critical]| {
            let about = "In the unit of the value. Empty: none.";
            let field = |id: &'static str, label: &'static str, state| {
                let field = Field::text(id, label, state, cx).about(about);
                div().flex_1().min_w(px(0.0)).child(field)
            };
            div()
                .flex()
                .gap(t.space.s3)
                .child(field("warning", "Warning from", warning))
                .child(field("critical", "Critical from", critical))
        });
        let wrong = self
            .wrong
            .clone()
            .map(|why| div().debug_selector(|| "wrong".into()).text_color(t.colors.danger).child(why));
        div()
            .flex()
            .flex_col()
            .gap(t.space.s4)
            .on_action(cx.listener(|o, _: &Confirm, window, cx| o.save(window, cx)))
            .child(Field::choice("metric", "Value", &self.metric, cx))
            .children(length)
            .children(limits)
            .children(wrong)
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .justify_end()
            .gap(Theme::get(cx).space.s2)
            .child(Button::new("cancel", Kind::Quiet, "Cancel").on_click(|_, window, _| window.remove_window()))
            .child(
                Button::new("save", Kind::Main, "Save options")
                    .off(self.saving)
                    .on_click(cx.listener(|o, _, window, cx| o.save(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_a_number_or_nothing() {
        assert_eq!([limit(" "), limit("80"), limit("7,5")], [Ok(None), Ok(Some(80.0)), Ok(Some(7.5))]);
        for typed in ["hot", "NaN", "inf"] {
            assert!(limit(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn only_values_that_the_kind_can_show_are_offered() {
        let of = |kind, metric| metrics(&DashboardWidget::new(kind, metric));
        assert_eq!(
            of(DashboardKind::TopProcesses, Metric::CpuTotal),
            [Metric::CpuTotal, Metric::Memory]
        );
        assert!(!of(DashboardKind::Ring, Metric::Battery).contains(&Metric::Fan));
        let app = Metric::Process("busy".into());
        assert_eq!(of(DashboardKind::Graph, app.clone())[0], app, "the one that it has stays");
    }
}
