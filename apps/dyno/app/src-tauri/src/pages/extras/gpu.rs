//! What each program does on the graphics chip.

use super::read::{drawn, kept, refresh, How, Read};
use crate::pages::lines::{fixed, list, number, wide, words, Holds, Line, List};
use crate::pages::parts::{column, row, said};
use crate::pages::words::{memory, percent};
use dyno_core::extras::gpu::{GpuProcess, GpuReport};
use dyno_core::protocol::{Reply, Request};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use paddock_desktop::state::Instead;

/// The tab.
pub(super) struct Gpu {
    read: Entity<Read<GpuReport>>,
    list: List,
    _hears: Subscription,
}

fn how() -> How<GpuReport> {
    How::Question(Request::GpuProcesses, |reply| match reply {
        Reply::Gpu(report) => Some(*report),
        _ => None,
    })
}

impl Gpu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let columns = vec![
            wide("process", "Process", 1.0).always(),
            fixed("load", "GPU load", 140.0).number(),
            fixed("memory", "GPU memory", 140.0).number(),
        ];
        let read = kept::<Read<GpuReport>>(cx);
        read.update(cx, |read, cx| read.first(how(), cx));
        let mut tab = Self {
            list: list(columns, None, "", cx),
            _hears: cx.observe(&read, |tab, _, cx| tab.sees(cx)),
            read,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let report = self.read.read(cx).last();
        let lines = report.map(|r| r.processes.iter().map(|p| process(p, Region::get(cx))).collect());
        self.list.holds_lines(lines.unwrap_or_default(), cx);
        cx.notify();
    }

    fn report(&self, report: &GpuReport, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let from = report.source.as_ref().map(|source| format!("From {source}."));
        let inside = if let Some(why) = &report.unavailable {
            Instead::away("no-gpu", "GPU use is not available", why.clone()).into_any_element()
        } else if report.processes.is_empty() {
            let more = "Programs that draw heavily or compute on the graphics chip appear here while they do.";
            Instead::nothing("no-gpu", "No process is using the GPU right now", more).into_any_element()
        } else {
            self.list.clone().into_any_element()
        };
        column(t.space.s3)
            .size_full()
            .child(
                row(t.space.s3)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .children(from.map(|from| said(t.text.body, from).text_color(t.colors.text_muted))),
                    )
                    .child(refresh("read-gpu", &self.read, cx)),
            )
            .child(div().flex_1().min_h(px(0.0)).child(inside))
            .into_any_element()
    }
}

impl Render for Gpu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(drawn("gpu", &self.read, |report| self.report(report, cx), cx))
    }
}

fn process(process: &GpuProcess, region: &Region) -> Line {
    let bytes = process.memory_bytes;
    vec![
        words(process.name.clone()),
        number(Some(process.gpu_percent.into()), |p| percent(p, region)),
        number(bytes.map(|b| b as f64), |_| memory(bytes.unwrap_or_default(), region)),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, line};
    use super::*;

    #[test]
    fn a_process_without_a_known_memory_says_so() {
        let of = |memory_bytes| {
            let process = GpuProcess {
                pid: 7,
                name: "Player".into(),
                gpu_percent: 12.4,
                memory_bytes,
            };
            line(&super::process(&process, &british()))
        };
        assert_eq!(of(None), "Player | 12 % | –");
        assert_eq!(of(Some(0)), "Player | 12 % | 0 B");
    }
}
