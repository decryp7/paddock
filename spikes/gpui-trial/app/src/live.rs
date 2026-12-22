//! A view that gets a new row ten times a second. Rows are made from their number, so a restart shows the same ones.

use crate::theme::{MONO, ROW, pd};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder, px, uniform_list,
};
use gpui_kit::component::h_flex;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const TICK: Duration = Duration::from_millis(100);
/// The most rows kept; the oldest go first.
pub const MAX_ROWS: u64 = 5_000;

/// What survives a move to another window and a restart.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveState {
    /// The number of the next row.
    pub next: u64,
    /// The selected row, by number.
    pub selected: Option<u64>,
    /// The row at the top of the view, with the part of it that is scrolled away.
    pub top: f64,
    /// New rows scroll into view.
    pub follow: bool,
}

pub struct LiveView {
    state: LiveState,
    scroll: UniformListScrollHandle,
    _ticks: Task<()>,
}

fn first(next: u64) -> u64 {
    next.saturating_sub(MAX_ROWS)
}

/// The text of a row.
fn row(seq: u64) -> (&'static str, String) {
    let level = ["Info", "Info", "Warning", "Info", "Info", "Error", "Info"][(seq % 7) as usize];
    (
        level,
        format!(
            "request {:04x} answered in {} ms",
            seq.wrapping_mul(2654435761) & 0xffff,
            3 + seq * 37 % 240
        ),
    )
}

impl LiveView {
    pub fn new(state: LiveState, cx: &mut Context<Self>) -> Self {
        let ticks = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |v, cx| v.add_row(cx)).is_err() {
                    return;
                }
            }
        });
        let view = Self {
            state,
            scroll: UniformListScrollHandle::new(),
            _ticks: ticks,
        };
        if !state.follow {
            let top = (state.top - first(state.next) as f64).max(0.0);
            view.set_top(top);
        }
        view
    }

    fn set_top(&self, rows: f64) {
        let base = self.scroll.0.borrow().base_handle.clone();
        base.set_offset(gpui::point(px(0.0), px(-(rows * f64::from(ROW)) as f32)));
    }

    fn top_rows(&self) -> f64 {
        f64::from(-f32::from(self.scroll.0.borrow().base_handle.offset().y) / ROW)
    }

    fn add_row(&mut self, cx: &mut Context<Self>) {
        let before = first(self.state.next);
        self.state.next += 1;
        if self.state.follow {
            self.scroll.scroll_to_bottom();
        } else if first(self.state.next) != before {
            // The oldest row went: the rows in view stay where they are.
            self.set_top((self.top_rows() - 1.0).max(0.0));
        }
        cx.notify();
    }

    /// The state to keep.
    pub fn state(&self) -> LiveState {
        LiveState {
            top: first(self.state.next) as f64 + self.top_rows(),
            ..self.state
        }
    }

    pub fn select(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.state.selected = Some(seq);
        cx.notify();
    }

    pub fn set_follow(&mut self, follow: bool, cx: &mut Context<Self>) {
        self.state.follow = follow;
        cx.notify();
    }

    /// Scrolls so that row `seq` is at the top.
    pub fn show(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.state.follow = false;
        self.set_top(seq.saturating_sub(first(self.state.next)) as f64);
        cx.notify();
    }
}

impl Render for LiveView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = pd(cx);
        let (start, count) = (first(self.state.next), self.state.next.min(MAX_ROWS) as usize);
        let list = uniform_list(
            "live-rows",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let seq = start + ix as u64;
                        let (level, text) = row(seq);
                        let selected = this.state.selected == Some(seq);
                        let colour = match level {
                            "Error" => t.danger,
                            "Warning" => t.warning,
                            _ => t.text_muted,
                        };
                        h_flex()
                            .id(("live-row", seq))
                            .debug_selector(move || format!("live-row-{seq}"))
                            .h(px(ROW))
                            .w_full()
                            .px_3()
                            .gap_3()
                            .text_size(px(12.0))
                            .font_family(MONO)
                            .hover(|s| s.bg(t.hover))
                            .when(selected, |d| d.bg(t.accent.opacity(0.22)))
                            .child(
                                div()
                                    .w(px(56.0))
                                    .text_color(t.text_subtle)
                                    .child(SharedString::from(seq.to_string())),
                            )
                            .child(div().w(px(60.0)).text_color(colour).child(level))
                            .child(div().text_color(t.text).child(SharedString::from(text)))
                            .on_click(cx.listener(move |v, _, _, cx| v.select(seq, cx)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .id("live-view")
            .debug_selector(|| "live-view".into())
            .size_full()
            .bg(t.surface_1)
            // A turn of the wheel stops following; the user is reading.
            .on_scroll(cx.listener(|v, _, _, cx| v.set_follow(false, cx)))
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_made_from_their_number() {
        assert_eq!(row(41), row(41));
        assert_eq!((first(10), first(MAX_ROWS + 3)), (0, 3));
    }
}
