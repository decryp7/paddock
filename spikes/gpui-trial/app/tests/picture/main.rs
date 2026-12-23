//! Pictures of the shell with its real text and drawing, made off the screen by the graphics card, compared with stored ones.
//! `UPDATE_PICTURES=1` stores new ones. Needs the main thread, so it brings its own `main`.

use gpui::{AnyWindowHandle, HeadlessAppContext};
use gpui_kit::test::TestWindowExt;
#[path = "../support/offscreen.rs"]
mod offscreen;

use gpui_trial::commands::ABOUT;
use gpui_trial::dyno::{Dashboard, Sheet};
use gpui_trial::events::Events;
use gpui_trial::timeline::Timeline;
use image::RgbaImage;
use offscreen::Offscreen;
use std::path::Path;
use std::time::Instant;

struct Shots {
    main: RgbaImage,
    dialog: RgbaImage,
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> RgbaImage {
    for _ in 0..3 {
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        cx.run_until_parked();
    }
    cx.capture_screenshot(window).unwrap()
}

/// Starts the app, arranges it by `commands` and takes its picture, then one of a dialog.
fn shots(commands: &[&str]) -> Shots {
    let mut app = Offscreen::start(commands);
    let main = draw(&mut app.cx, app.main);
    app.command(ABOUT);
    let window = app.main.window_id();
    let dialog = app.cx.update(|cx| gpui_trial::dialogs::blocking(window, cx)).unwrap();
    let dialog = draw(&mut app.cx, dialog);
    Shots { main, dialog }
}

/// Dyno's dashboard in the sizes of its own screenshots.
fn dyno(theme: &str, state: &str, height: f32, prepare: fn(&mut Dashboard)) -> RgbaImage {
    let mut app = Offscreen::start(if theme == "light" { &["view.dark"] } else { &[] });
    let (window, view) = app.page("dyno", 1440.0, height);
    app.command(&format!("dyno.state:{state}"));
    let page = view.downcast::<Dashboard>().unwrap();
    app.cx.update(|cx| page.update(cx, |p, _| prepare(p)));
    draw(&mut app.cx, window)
}

fn dyno_pictures() {
    let as_it_is: fn(&mut Dashboard) = |_| {};
    let edit: fn(&mut Dashboard) = |p| (p.editing, p.sheet, p.diagnosed) = (true, Some(Sheet::Add), false);
    compare("dyno-dark", &dyno("dark", "ready", 2352.0, as_it_is));
    compare("dyno-light", &dyno("light", "ready", 2352.0, as_it_is));
    compare("dyno-edit-dark", &dyno("dark", "ready", 900.0, edit));
    compare("dyno-edit-light", &dyno("light", "ready", 900.0, edit));
    for state in ["loading", "empty", "error"] {
        compare(&format!("dyno-{state}"), &dyno("dark", state, 2352.0, as_it_is));
    }
}

fn timeline_pictures() {
    for (name, theme) in [("timeline-dark", "dark"), ("timeline-light", "light")] {
        let mut app = Offscreen::start(if theme == "light" { &["view.dark"] } else { &[] });
        let (window, view) = app.page("timeline", 1440.0, 900.0);
        let page = view.downcast::<Timeline>().unwrap();
        draw(&mut app.cx, window);
        app.cx
            .update(|cx| page.update(cx, |p, _| p.axis.show(1_792_670_400_000.0, 1_792_681_200_000.0)));
        let shot = draw(&mut app.cx, window);
        compare(name, &shot);
        let saved = app.cx.update(|cx| page.update(cx, |p, cx| p.export(cx))).unwrap();
        let svg = std::fs::read_to_string(saved).unwrap();
        if theme == "dark" {
            std::fs::write(stored("timeline").with_extension("svg"), &svg).unwrap();
        }
        let part = svg_differs(&app, &shot, &svg);
        println!("{name}: the SVG file differs from the window in {:.2}% of the plots", part * 100.0);
        assert!(part < 0.01, "the SVG file is another picture");
        // The comparison sees a small change: one of the eight lines is missing.
        let line = svg.lines().find(|l| l.starts_with("<polyline")).unwrap();
        let without = svg_differs(&app, &shot, &svg.replace(line, ""));
        assert!(without > part + 0.001, "a missing line was not seen: {without} after {part}");
        println!("{name}: without one line {:.2}%", without * 100.0);
    }
}

/// The part of the plots' pixels that look different in the window and in the file. The column of names is left out: GPUI's SVG
/// renderer has the system's fonts only, not the bundled one.
fn svg_differs(app: &Offscreen, shot: &RgbaImage, svg: &str) -> f64 {
    let image = app.cx.app.borrow().svg_renderer().render_single_frame(svg.as_bytes(), 1.0).unwrap();
    // The renderer doubles the scale it is given.
    let (width, height) = (image.size(0).width.0 as u32, image.size(0).height.0 as u32);
    let bytes = image.as_bytes(0).unwrap();
    // The picture begins below the title bar and the toolbar, and its last pixel row may be cut.
    let down = shot.height() - height;
    let (left, right) = (232 * 2, width - 40);
    let mut differs = 0u64;
    for y in 0..height {
        for x in left..right {
            let i = ((y * width + x) * 4) as usize;
            let there = shot.get_pixel(x, y + down).0;
            // The renderer gives blue first.
            let far = [(0, 2), (1, 1), (2, 0)].iter().any(|(a, b)| there[*a].abs_diff(bytes[i + b]) > 64);
            differs += u64::from(far);
        }
    }
    differs as f64 / (f64::from(height) * f64::from(right - left))
}

/// Where the colour changes along a line, in half px: the edges of the panels it crosses.
fn edges(p: &RgbaImage, along_x: bool, at: u32) -> Vec<u32> {
    let pixel = |i: u32| if along_x { p.get_pixel(i, at) } else { p.get_pixel(at, i) };
    let length = if along_x { p.width() } else { p.height() };
    let near = |a: u32, b: u32| pixel(a).0.iter().zip(pixel(b).0).all(|(x, y)| x.abs_diff(y) <= 2);
    // A hairline or a rounded pixel is one edge, not two.
    (3..length)
        .filter(|i| !near(i - 1, *i) && (2..=3).all(|n| near(i - n, i - 1)))
        .collect()
}

/// Puts our picture beside today's (`DYNO_PICTURES` names the folder) and prints how far each panel's edges are apart.
fn beside(ours: &str, today: &str) {
    let folder = std::env::var("DYNO_PICTURES").expect("DYNO_PICTURES names the folder with Dyno's screenshots");
    let open = |p: &Path| image::open(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())).to_rgba8();
    let a = open(&Path::new(&folder).join(format!("{today}.png")));
    let b = open(&stored(ours));
    assert_eq!(a.dimensions(), b.dimensions(), "{ours}: another size than {today}");
    let gap = 40;
    let mut both = RgbaImage::from_pixel(a.width() * 2 + gap, a.height(), image::Rgba([128, 128, 128, 255]));
    image::imageops::replace(&mut both, &a, 0, 0);
    image::imageops::replace(&mut both, &b, i64::from(a.width() + gap), 0);
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../screenshots/beside-{ours}.png"));
    both.save(&out).unwrap();
    // Through the empty padding at the top of each row of panels, and down the empty padding at a panel's left side.
    let lines = [
        ("across, row 1", true, 351),
        ("across, row 2", true, 831),
        ("across, row 3", true, 1071),
        ("across, row 4", true, 1231),
    ];
    for (name, along_x, css) in lines
        .into_iter()
        .chain([("down, left panels", false, 251), ("down, right panels", false, 1405)])
    {
        if along_x && css * 2 >= a.height() {
            continue;
        }
        println!(
            "{ours}: {name}:\n  today {:?}\n  trial {:?}",
            edges(&a, along_x, css * 2),
            edges(&b, along_x, css * 2)
        );
    }
}

/// The number of pixels that differ, or `None` for another size.
fn difference(a: &RgbaImage, b: &RgbaImage) -> Option<usize> {
    (a.dimensions() == b.dimensions()).then(|| a.pixels().zip(b.pixels()).filter(|(x, y)| x != y).count())
}

/// The stored pictures; `PICTURES_DIR` names another folder (the Linux set is made beside the macOS one, never over it).
fn stored(name: &str) -> std::path::PathBuf {
    let folder = std::env::var_os("PICTURES_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures"));
    folder.join(format!("{name}.png"))
}

/// A picture that shows one colour or a few is a window that was not drawn. `PICTURES_PLANT_BLANK=1` plants that fault.
fn assert_drawn(name: &str, now: &RgbaImage) {
    let mut seen = std::collections::HashSet::new();
    for p in now.pixels() {
        seen.insert(p.0);
        if seen.len() > 64 {
            return;
        }
    }
    panic!("{name}: the picture has only {} colours; the window was not drawn", seen.len());
}

fn compare(name: &str, now: &RgbaImage) {
    let stored = stored(name);
    let planted;
    let now = if std::env::var_os("PICTURES_PLANT_BLANK").is_some() {
        planted = RgbaImage::from_pixel(now.width(), now.height(), image::Rgba([30, 30, 30, 255]));
        &planted
    } else {
        now
    };
    assert_drawn(name, now);
    if std::env::var_os("UPDATE_PICTURES").is_some() {
        std::fs::create_dir_all(stored.parent().unwrap()).unwrap();
        now.save(&stored).unwrap();
        return println!("{name}: stored");
    }
    let old = image::open(&stored)
        .unwrap_or_else(|e| panic!("{}: {e}; UPDATE_PICTURES=1 stores it", stored.display()))
        .into_rgba8();
    let differs = difference(&old, now);
    if differs != Some(0) {
        let at = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-now.png"));
        now.save(&at).unwrap();
        panic!(
            "{name}: {differs:?} pixels differ; stored {}, now {}",
            stored.display(),
            at.display()
        );
    }
    println!("{name}: same as the stored picture");
}

fn main() {
    // PICTURES=<group> makes only that group.
    let only = std::env::var("PICTURES").ok();
    let wants = |group: &str| only.as_deref().is_none_or(|o| o == group);
    if only.as_deref() == Some("beside") {
        for theme in ["dark", "light"] {
            beside(&format!("dyno-{theme}"), &format!("dashboard-full-{theme}"));
            beside(&format!("dyno-edit-{theme}"), &format!("widgets-edit-{theme}"));
        }
        return;
    }
    if wants("dyno") {
        dyno_pictures();
    }
    if wants("timeline") {
        timeline_pictures();
    }
    if wants("events") {
        for (name, theme) in [("events-dark", "dark"), ("events-light", "light")] {
            let mut app = Offscreen::start(if theme == "light" { &["view.dark"] } else { &[] });
            let (window, view) = app.page("events", 1440.0, 900.0);
            let page = view.downcast::<Events>().unwrap();
            draw(&mut app.cx, window);
            app.cx.update(|cx| {
                page.update(cx, |p, cx| {
                    p.live = false;
                    p.jump("49999600", cx);
                    p.selected = Some((49_999_595, 49_999_599));
                })
            });
            compare(name, &draw(&mut app.cx, window));
        }
    }
    if !wants("shell") {
        return;
    }
    let dark = ["view.show:overview", "view.float:notes"];
    let light = ["view.dark", "view.in-window-menu", "view.split:live"];
    let start = Instant::now();
    let first = shots(&dark);
    println!("one start with two pictures: {:?}", start.elapsed());
    compare("shell-dark", &first.main);
    compare("dialog-dark", &first.dialog);
    let light = shots(&light);
    compare("shell-light", &light.main);
    compare("dialog-light", &light.dialog);
    for run in 2..=10 {
        let again = shots(&dark);
        assert_eq!(
            difference(&first.main, &again.main),
            Some(0),
            "run {run} drew the shell differently"
        );
        assert_eq!(
            difference(&first.dialog, &again.dialog),
            Some(0),
            "run {run} drew the dialog differently"
        );
    }
    println!("10 runs: no pixel differs");
    // The comparison sees a small change: the status bar's word.
    let busy = shots(&["view.show:overview", "view.float:notes", "view.tray-busy"]);
    let changed = difference(&first.main, &busy.main);
    assert!(changed.is_some_and(|n| n > 0), "another word in the status bar was not seen");
    println!("another word in the status bar: {changed:?} pixels differ");
}
