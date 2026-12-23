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

/// `LOG_BUFFER=1` prints GPUI's own log lines about the graphics card's instance buffer with this process's memory beside each.
struct BufferLog;

impl log::Log for BufferLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        let text = r.args().to_string();
        if text.contains("instance buffer") {
            println!("LOG {:.0} MB: {text}", memory_mb());
        }
    }
    fn flush(&self) {}
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// libmalloc: gives the pages of freed blocks back to the system; `zone` null means every zone, `goal` 0 means all it can.
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

/// The kinds of memory this process holds, from `vmmap --summary` (only with `LOG_BUFFER=1`): the graphics memory is `IOAccelerator`.
fn kinds(when: &str) {
    if std::env::var_os("LOG_BUFFER").is_none() {
        return;
    }
    let out = std::process::Command::new("/usr/bin/vmmap").args(["--summary", &std::process::id().to_string()]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    println!("VMMAP {when}:");
    // The region table, only the kinds that hold 10 MB or more dirty or swapped (the fourth size column is the resident-and-dirty one).
    let mut in_table = false;
    for l in text.lines() {
        if l.starts_with("REGION TYPE") || l.starts_with("Physical footprint") {
            println!("VMMAP   {l}");
            in_table = l.starts_with("REGION TYPE");
        } else if l.starts_with("TOTAL") {
            println!("VMMAP   {l}");
            in_table = false;
        } else if in_table && l.split_whitespace().any(|w| w.ends_with('M') && w.trim_end_matches('M').parse::<f64>().is_ok_and(|v| v >= 10.0)) {
            println!("VMMAP   {l}");
        }
    }
}

/// `SITES=1`: counts every heap block of 1 MiB or more by the stack that asked for it (a growing Vec asks again and again).
mod sites {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::Mutex;

    pub struct Counting;
    thread_local! { static INSIDE: Cell<bool> = const { Cell::new(false) }; }
    static TABLE: Mutex<Option<HashMap<String, (u64, u64, usize)>>> = Mutex::new(None);
    static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    pub fn switch(on: bool) {
        ON.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    fn note(size: usize) {
        if size < 1 << 20 || !ON.load(std::sync::atomic::Ordering::Relaxed) || INSIDE.with(|i| i.replace(true)) {
            return;
        }
        let text = std::backtrace::Backtrace::force_capture().to_string();
        let key: Vec<&str> = text.lines().filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit()) && l.contains(": ")).skip(2).take(14).collect();
        let key = key.join("\n");
        let mut t = TABLE.lock().unwrap();
        let e = t.get_or_insert_with(HashMap::new).entry(key).or_insert((0, 0, 0));
        e.0 += 1;
        e.1 += size as u64;
        e.2 = e.2.max(size);
        INSIDE.with(|i| i.set(false));
    }

    pub fn print(top: usize) {
        let t = TABLE.lock().unwrap();
        let mut all: Vec<_> = t.iter().flatten().collect();
        all.sort_by_key(|(_, v)| std::cmp::Reverse(v.1));
        for (key, (n, total, max)) in all.into_iter().take(top) {
            println!("SITE {n} blocks, {:.0} MB asked in all, largest {:.1} MB:\n{key}", *total as f64 / 1048576.0, *max as f64 / 1048576.0);
        }
    }

    // SAFETY: every call is passed to the system allocator unchanged; the counting only reads the size.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            note(l.size());
            unsafe { System.alloc(l) }
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) }
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            note(l.size());
            unsafe { System.alloc_zeroed(l) }
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
            note(new);
            unsafe { System.realloc(p, l, new) }
        }
    }
}

#[global_allocator]
static ALLOC: sites::Counting = sites::Counting;

/// The physical footprint `vmmap` reports for this process (what Activity Monitor calls its memory: the graphics memory counts).
fn footprint() -> String {
    let out = std::process::Command::new("/usr/bin/vmmap").args(["--summary", &std::process::id().to_string()]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().find(|l| l.starts_with("Physical footprint:")).and_then(|l| l.split_whitespace().last()).unwrap_or("?").to_string()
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
    println!("{what}: memory before the read-back {:.0} MB, footprint {}", memory_mb(), footprint());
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
    if std::env::var_os("LOG_BUFFER").is_some() {
        log::set_logger(&BufferLog).expect("one logger");
        log::set_max_level(log::LevelFilter::Info);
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
    if only.as_deref() == Some("rounds") {
        rounds();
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
    kinds("timeline page open");
    let show = |app: &mut Offscreen, name: &str, change: &dyn Fn(&mut Timeline, usize)| {
        frames(app, w, name, 600, |app, i| {
            app.cx.update(|cx| {
                page.update(cx, |p, cx| {
                    change(p, i);
                    cx.notify();
                })
            })
        });
        kinds(name);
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
    println!("timeline, before the app is dropped: {:.0} MB", memory_mb());
    drop(show);
    drop(page);
    drop(app);
    println!("timeline, after the app is dropped: {:.0} MB", memory_mb());
    kinds("after the app is dropped");
    #[cfg(target_os = "macos")]
    if std::env::var_os("RELIEF").is_some() {
        // SAFETY: a plain libmalloc call with no pointer given.
        let given = unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
        println!("timeline, after malloc_zone_pressure_relief gave back {:.0} MB: {:.0} MB", given as f64 / 1048576.0, memory_mb());
        kinds("after the relief");
    }
}

/// Open, scroll and close the timeline `ROUNDS` times: one level (kept blocks, reused) or a rise every round (a leak).
fn rounds() {
    let n: usize = std::env::var("ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    sites::switch(std::env::var_os("SITES").is_some());
    for round in 1..=n {
        {
            let mut app = Offscreen::start(&[]);
            let (w, view) = app.page("timeline", 1440.0, 900.0);
            let page = view.downcast::<Timeline>().unwrap();
            app.cx.capture_screenshot(w).unwrap();
            // No read-back (`READBACK=1` adds the 60 screenshots `frames` takes): a real window reads nothing back.
            for i in 0..620 {
                app.cx.update(|cx| {
                    page.update(cx, |p, cx| {
                        p.scroll.set_offset(point(px(0.0), px(-((i as f32 * 20.0) % 19_000.0))));
                        cx.notify();
                    })
                });
                app.cx.update_window(w, |_, w, cx| w.render_frame(cx)).unwrap();
            }
            if std::env::var_os("READBACK").is_some() {
                for _ in 0..60 {
                    app.cx.capture_screenshot(w).unwrap();
                }
            }
            if round == 1 {
                println!("ROUND 1 before the page is closed: RSS {:.0} MB, footprint {}", memory_mb(), footprint());
            }
        }
        let out = std::process::Command::new("/usr/bin/vmmap").args(["--summary", &std::process::id().to_string()]).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let footprint = text.lines().find(|l| l.starts_with("Physical footprint:")).map_or("?", |l| l.split_whitespace().last().unwrap_or("?"));
        println!("ROUND {round}: RSS {:.0} MB, footprint {footprint}", memory_mb());
    }
    sites::switch(false);
    sites::print(6);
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
