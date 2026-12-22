//! "About this trial": what draws the windows, how many frames a second, how much memory; the same facts go to the log.

use crate::dyno::controls::STRONG;
use crate::system::{self, Adapter};
use crate::theme::pd;
use gpui::{AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Task, Window, div, px};
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use std::time::{Duration, Instant};

/// Frames are counted over this time.
const SPAN: Duration = Duration::from_secs(1);
/// The log gets a line this often while the window is open.
const LOG_EVERY: u32 = 10;

pub struct About {
    pub adapter: Adapter,
    pub fps: Option<f64>,
    pub memory: Option<u64>,
    frames: u32,
    _count: Task<()>,
}

impl About {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let adapter = system::adapter(window);
        log(&adapter);
        let count = cx.spawn(async move |page, cx| {
            let mut spans = 0;
            let mut from = Instant::now();
            loop {
                cx.background_executor().timer(SPAN).await;
                let memory = cx.background_spawn(async { system::memory() }).await;
                let there = page.update(cx, |p, cx| {
                    p.fps = Some(f64::from(std::mem::take(&mut p.frames)) / from.elapsed().as_secs_f64());
                    (p.memory, from) = (memory, Instant::now());
                    if spans % LOG_EVERY == 0 {
                        log::info!("{:.0} frames a second, {}", p.fps.unwrap_or_default(), megabytes(memory));
                    }
                    cx.notify();
                });
                if there.is_err() {
                    return;
                }
                spans += 1;
            }
        });
        Self {
            adapter,
            fps: None,
            memory: system::memory(),
            frames: 0,
            _count: count,
        }
    }
}

pub fn log(a: &Adapter) {
    log::info!("graphics adapter: {}, driver {}, drawn by {}", a.name, a.driver, drawn_by(a));
}

fn drawn_by(a: &Adapter) -> &'static str {
    match a.software {
        Some(true) => "the processor (no usable graphics card)",
        Some(false) => "the graphics card",
        None => "not reported by this system",
    }
}

fn megabytes(bytes: Option<u64>) -> String {
    bytes.map_or("memory not known".into(), |b| {
        format!("{:.0} MB of memory", b as f64 / 1024.0 / 1024.0)
    })
}

impl Render for About {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Frames are only drawn when something changed, so this window asks for every one it can get.
        self.frames += 1;
        window.request_animation_frame();
        let t = pd(cx);
        let line = |name: &'static str, value: String| {
            h_flex()
                .items_start()
                .child(div().w(px(150.0)).flex_none().text_color(t.text_muted).child(name))
                .child(div().flex_1().min_w_0().child(value))
        };
        v_flex()
            .debug_selector(|| "about-trial".into())
            .size_full()
            .bg(t.bg)
            .text_color(t.text)
            .text_size(px(13.0))
            .child(
                TitleBar::new()
                    .h(px(41.0))
                    .bg(t.surface_1)
                    .border_b_1()
                    .border_color(t.hairline)
                    .child(div().font_weight(STRONG).child("About this trial")),
            )
            .child(
                v_flex()
                    .p(px(20.0))
                    .gap(px(12.0))
                    .child(line(
                        "Version",
                        format!(
                            "{} for {} {}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS,
                            std::env::consts::ARCH
                        ),
                    ))
                    .child(line("Graphics adapter", self.adapter.name.clone()))
                    .child(line("Driver", self.adapter.driver.clone()))
                    .child(line("Drawn by", drawn_by(&self.adapter).into()))
                    .child(line(
                        "Frames",
                        self.fps.map_or("counting".into(), |f| format!("{f:.0} a second in this window")),
                    ))
                    .child(line("Memory", megabytes(self.memory))),
            )
    }
}
