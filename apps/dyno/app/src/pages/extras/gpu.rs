//! What each program does on the graphics chip.

use crate::data::{Asked, Counts, From, How, Question};
use crate::pages::lines::{answered, fixed, hears, list, number, number_or, wide, words, Holds, Line, List};
use crate::pages::parts::{column, note, row, said, Tone};
use crate::pages::words::{memory, percent};
use dyno_core::extras::gpu::{GpuProcess, GpuReport};
use dyno_core::protocol::{Reply, Request};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{div, px, AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window};
use paddock_desktop::state::Instead;

/// The tab.
pub(super) struct Gpu {
    read: Entity<Asked<OnGpu>>,
    list: List,
    /// The list has a column for the memory.
    memory: bool,
    _hears: [Subscription; 2],
}

/// What the programs do on the graphics chip.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct OnGpu;

impl Question for OnGpu {
    type Answer = GpuReport;
    const COUNTS: Counts = Counts::Once;

    fn how(&self) -> How<GpuReport> {
        How::Ask(Request::GpuProcesses, |reply| match reply {
            Reply::Gpu(report) => Some(*report),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the graphics chip".into()
    }

    fn from(_: &GpuReport) -> From {
        From::Asked
    }
}

impl Gpu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let read = Asked::<OnGpu>::kept(cx);
        read.update(cx, |read, cx| read.first(OnGpu, cx));
        let mut tab = Self {
            list: processes(true, cx),
            memory: true,
            _hears: hears(&read, Self::sees, cx),
            read,
        };
        tab.sees(cx);
        tab
    }

    fn sees(&mut self, cx: &mut Context<Self>) {
        let report = answered(&self.read, cx);
        let memory = report.is_none_or(|r| names_memory(&r.processes));
        let lines = report.map(|r| r.processes.iter().map(|p| process(p, Region::get(cx))).collect());
        if memory != self.memory {
            self.memory = memory;
            self.list = processes(memory, cx);
        }
        self.list.holds_lines(lines.unwrap_or_default(), cx);
        cx.notify();
    }

    fn report(&self, report: &GpuReport, cx: &App) -> AnyElement {
        let t = Theme::get(cx);
        let from = report.source.as_ref().map(|source| format!("From {source}."));
        let left_out = (report.left_out > 0).then(|| {
            let n = Region::get(cx).number(report.left_out.into(), 0);
            let words = format!("Lines of the tool that Dyno could not read: {n}. A process may be missing here.");
            note("gpu-left-out", Tone::Warning, words, cx)
        });
        let inside = if let Some(why) = &report.unavailable {
            Instead::away("gpu-not-known", "GPU use is not available", why.clone()).into_any_element()
        } else if report.processes.is_empty() && left_out.is_none() {
            let more = "Programs that draw heavily or compute on the graphics chip appear here while they do.";
            Instead::nothing("no-gpu", "No process is using the GPU", more).into_any_element()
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
                    .child(self.read.read(cx).refresh("read-gpu")),
            )
            .children(left_out)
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
            .child(self.read.read(cx).draw("gpu", |report| self.report(report, cx), cx))
    }
}

/// Not every system says how much memory a process has on the graphics chip. A column in which nothing is known helps nobody.
fn names_memory(processes: &[GpuProcess]) -> bool {
    processes.is_empty() || processes.iter().any(|p| p.memory_bytes.is_some())
}

fn processes(memory: bool, cx: &mut App) -> List {
    let mut columns = vec![wide("process", "Process", 1.0).always(), fixed("load", "GPU load", 140.0).number()];
    columns.extend(memory.then(|| fixed("memory", "GPU memory", 140.0).number()));
    list(columns, None, "", cx)
}

fn process(process: &GpuProcess, region: &Region) -> Line {
    let bytes = process.memory_bytes;
    vec![
        words(process.name.clone()),
        number(process.gpu_percent.into(), |p| percent(p, region)),
        number_or(
            bytes.map(|b| b as f64),
            "The system does not say how much memory of the graphics chip this process uses.",
            |_| memory(bytes.unwrap_or_default(), region),
        ),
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
        assert_eq!(of(None), "Player | 12 % | not known");
        assert_eq!(of(Some(0)), "Player | 12 % | 0 B");
        let with = |memory_bytes| GpuProcess {
            pid: 7,
            name: "Player".into(),
            gpu_percent: 12.4,
            memory_bytes,
        };
        assert!(!names_memory(&[with(None), with(None)]), "Windows and macOS name none");
        assert!(names_memory(&[with(None), with(Some(0))]) && names_memory(&[]));
    }
}
