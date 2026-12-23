//! What a frame costs, without a screen: the program's own work for a frame (view, layout, drawing list), and the graphics card's
//! part with the picture read back. `--release` or the numbers mean nothing. A run without `MEASURE=1` measures nothing.

#[path = "../support/offscreen.rs"]
mod offscreen;

use gpui::{AnyWindowHandle, Modifiers, ScrollDelta, ScrollEvent, point, px};
use gpui_kit::test::TestWindowExt;
use gpui_trial::dyno::Dashboard;
use gpui_trial::events::Events;
use gpui_trial::events::matches::Filter;
use gpui_trial::events::rows::STORED;
use gpui_trial::timeline::Timeline;
use gpui_trial::timeline::data::{FROM, TO};
use offscreen::Offscreen;
use std::time::{Duration, Instant};

/// The time between two frames at 60 frames a second.
const LIMIT: Duration = Duration::from_micros(16_700);

fn memory_mb() -> f64 {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().unwrap() / 1024.0
}

fn report(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |p: f64| times[((times.len() - 1) as f64 * p) as usize].as_secs_f64() * 1000.0;
    let over = times.iter().filter(|t| **t > LIMIT).count();
    println!(
        "{what}: {} frames, ms: median {:.2}, p95 {:.2}, p99 {:.2}, max {:.2}; over 16.7 ms: {over}",
        times.len(),
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0)
    );
}

/// Draws `frames` frames after a change each: first only our work, then with the graphics card and the picture read back.
fn frames(app: &mut Offscreen, w: AnyWindowHandle, what: &str, frames: usize, mut change: impl FnMut(&mut Offscreen, usize)) {
    // The first frames shape the text and warm up.
    let mut times = vec![];
    for i in 0..frames + 20 {
        let start = Instant::now();
        change(app, i);
        app.cx.update_window(w, |_, w, cx| w.render_frame(cx)).unwrap();
        if i >= 20 {
            times.push(start.elapsed());
        }
    }
    report(what, times);
    let mut times = vec![];
    for i in 0..60 {
        change(app, frames + i);
        let start = Instant::now();
        app.cx.capture_screenshot(w).unwrap();
        times.push(start.elapsed());
    }
    println!("{what}: memory {:.0} MB", memory_mb());
    report(&format!("{what}, the graphics card and reading back 2880x1800"), times);
}

fn wheel(app: &mut Offscreen, w: AnyWindowHandle, at: (f32, f32), d: (f32, f32)) {
    let event = ScrollEvent {
        position: point(px(at.0), px(at.1)),
        delta: ScrollDelta::Pixels(point(px(d.0), px(d.1))),
        modifiers: Modifiers::default(),
        ..Default::default()
    };
    app.cx
        .update_window(w, |_, w, cx| {
            w.dispatch_event(gpui::InputEvent::to_platform_input(event), cx);
        })
        .unwrap();
}

fn main() {
    if std::env::var_os("MEASURE").is_none() {
        return println!("not measured: MEASURE=1 starts it");
    }
    let only = std::env::var("ONLY").ok();
    let wants = |part: &str| only.as_deref().is_none_or(|o| o == part);
    if cfg!(debug_assertions) {
        return println!("not measured: this is not the release build");
    }
    if wants("starts") {
        starts();
    }
    if wants("events") {
        events();
    }
    if wants("filter") {
        filter();
    }
    if wants("timeline") {
        timeline();
    }
    if wants("dyno") {
        dyno();
    }
}

fn starts() {
    println!("memory at the start: {:.0} MB", memory_mb());
    for id in ["dyno", "timeline", "events"] {
        let mut first = vec![];
        for _ in 0..5 {
            let start = Instant::now();
            let mut app = Offscreen::start(&[]);
            let started = start.elapsed();
            let (w, _) = app.page(id, 1440.0, 900.0);
            app.cx.capture_screenshot(w).unwrap();
            first.push((started, start.elapsed()));
        }
        let list: Vec<_> = first
            .iter()
            .map(|(a, b)| format!("{:.0}+{:.0}", a.as_secs_f64() * 1e3, (*b - *a).as_secs_f64() * 1e3))
            .collect();
        println!("{id}: start of the app + first picture of the page, ms: {}", list.join(", "));
    }
}

fn events() {
    let mut app = Offscreen::start(&[]);
    let (w, view) = app.page("events", 1440.0, 900.0);
    let page = view.downcast::<Events>().unwrap();
    app.cx.capture_screenshot(w).unwrap();
    // The wheel reaches the list, or the frames below would measure nothing.
    let top = |app: &mut Offscreen| app.cx.update(|cx| page.read(cx).scroll.top);
    let first = top(&mut app);
    wheel(&mut app, w, (600.0, 400.0), (0.0, 90.0));
    assert_eq!(first - top(&mut app), 90.0);
    let before = memory_mb();
    println!("events page open, 50 million rows: {before:.0} MB");
    for (name, row) in [("the start", "1"), ("row 900,000", "900000"), ("the end", "49999000")] {
        app.cx.update(|cx| page.update(cx, |p, cx| p.jump(row, cx)));
        // As fast as the hand of a hurried reader: 90 px a frame are 5,400 px a second.
        frames(
            &mut app,
            w,
            &format!("events, scrolling 90 px a frame from {name}"),
            1000,
            |app, i| wheel(app, w, (600.0, 400.0), (0.0, if i % 400 < 200 { -90.0 } else { 90.0 })),
        );
    }
    app.cx.update(|cx| page.update(cx, |p, cx| p.newest(cx)));
    frames(&mut app, w, "events, following 1,000 new rows a second", 1000, |app, _| {
        app.cx.advance_clock(Duration::from_millis(100));
        app.cx.run_until_parked();
    });
    // The whole length once, in 3,000 steps.
    let step = 50_000_000.0 * 24.0 / 3000.0;
    app.cx.update(|cx| page.update(cx, |p, _| p.scroll.to(0.0)));
    frames(&mut app, w, "events, through all rows", 3000, |app, _| {
        app.cx.update(|cx| {
            page.update(cx, |p, cx| {
                p.scroll.by(step);
                cx.notify();
            })
        })
    });
    println!(
        "events after 7,000 frames through all rows: {:.0} MB, {:+.0} MB",
        memory_mb(),
        memory_mb() - before
    );
}

fn filter() {
    let filter = Filter::parse("error gateway");
    let start = Instant::now();
    let kept = filter.scan(0..2_000_000).iter().filter(|k| **k).count();
    let one = start.elapsed().as_secs_f64();
    println!(
        "filter, one thread: 2 million rows in {:.0} ms, {kept} kept; 50 million would take {:.1} s",
        one * 1e3,
        one * 25.0
    );
    let start = Instant::now();
    std::thread::scope(|s| {
        for part in 0..4u64 {
            let filter = &filter;
            s.spawn(move || {
                let mut from = part * STORED / 4;
                while from < (part + 1) * STORED / 4 {
                    filter.scan(from..from + 250_000);
                    from += 250_000;
                }
            });
        }
    });
    println!(
        "filter, four threads: all 50 million rows in {:.1} s",
        start.elapsed().as_secs_f64()
    );
}

fn timeline() {
    let mut app = Offscreen::start(&[]);
    let (w, view) = app.page("timeline", 1440.0, 900.0);
    let page = view.downcast::<Timeline>().unwrap();
    app.cx.capture_screenshot(w).unwrap();
    println!("timeline page open: {:.0} MB", memory_mb());
    let show = |app: &mut Offscreen, name: &str, change: &dyn Fn(&mut Timeline, usize)| {
        frames(app, w, name, 600, |app, i| {
            app.cx.update(|cx| {
                page.update(cx, |p, cx| {
                    change(p, i);
                    cx.notify();
                })
            })
        });
    };
    show(&mut app, "timeline, all 12 hours, lanes scrolling", &|p, i| {
        let y = (i as f32 * 20.0) % 19_000.0;
        p.scroll.set_offset(point(px(0.0), px(-y)));
    });
    show(&mut app, "timeline, zooming in and out", &|p, i| {
        let factor = if i % 200 < 100 { 0.96 } else { 1.0 / 0.96 };
        p.axis.zoom(FROM + 0.6 * (TO - FROM), factor);
    });
    show(&mut app, "timeline, moving a tenth of the time", &|p, i| {
        if i == 0 {
            p.axis.show(FROM, FROM + (TO - FROM) / 10.0);
        }
        p.axis.pan(if i % 400 < 200 { 60_000.0 } else { -60_000.0 });
    });
}

fn dyno() {
    let mut app = Offscreen::start(&[]);
    let (w, view) = app.page("dyno", 1440.0, 900.0);
    let page = view.downcast::<Dashboard>().unwrap();
    app.cx.capture_screenshot(w).unwrap();
    println!("dyno page open: {:.0} MB", memory_mb());
    frames(&mut app, w, "dyno, one second of new values a frame", 600, |app, _| {
        app.cx.advance_clock(Duration::from_secs(1));
        app.cx.run_until_parked();
    });
    frames(&mut app, w, "dyno, scrolling the page", 600, |app, i| {
        wheel(app, w, (700.0, 400.0), (0.0, if i % 100 < 50 { -28.0 } else { 28.0 }))
    });
    let page = &page;
    frames(&mut app, w, "dyno, a new window width each frame", 200, |app, i| {
        let width = 1440.0 - (i % 100) as f32 * 4.0;
        app.cx
            .update_window(w, |_, w, _| w.resize(gpui::size(px(width), px(900.0))))
            .unwrap();
        app.cx.simulate_window_scale_factor_change(w, 2.0);
        app.cx.update(|cx| page.update(cx, |_, cx| cx.notify()));
    });
}
