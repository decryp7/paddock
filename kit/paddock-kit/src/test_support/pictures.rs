//! Pictures of windows with their real fonts, drawn by the graphics card off the screen, on macOS and Linux.
//!
//! They need the main thread. So a test program for them says `harness = false` and gives its tests to [`run`].

use crate::theme::Look;
use gpui::{
    AnyWindowHandle, App, AssetSource, Bounds, Entity, HeadlessAppContext, Render, Window, WindowBounds, WindowOptions, point, px, size,
};
use gpui_kit::test::TestWindowExt;
use image::RgbaImage;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

/// A program that draws off the screen.
pub struct Studio {
    cx: HeadlessAppContext,
}

impl Studio {
    /// Starts one, with the real fonts.
    #[expect(
        clippy::disallowed_methods,
        reason = "only the fonts are taken from it: it opens no window and starts no program"
    )]
    pub fn new(look: Look, assets: impl AssetSource) -> Self {
        let text = gpui_platform::current_platform(true).text_system();
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| super::prepare(look, cx));
        Self { cx }
    }

    /// Does something with the program.
    pub fn update<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        let result = self.cx.update(f);
        self.cx.run_until_parked();
        result
    }

    /// Opens a window of this size and draws it, two pixels for each unit of length.
    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    #[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
    pub fn shoot<V: Render>(
        &mut self,
        width: f32,
        height: f32,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> RgbaImage {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(height)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: false,
            show: false,
            ..Default::default()
        };
        let opening = self.update(|cx| gpui_kit::open_window(options, cx, build));
        let (window, _) = futures::FutureExt::now_or_never(opening)
            .expect("a window in memory opens at once")
            .expect("the window opens");
        self.cx.simulate_window_scale_factor_change(window, 2.0);
        self.draw(window)
    }

    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    fn draw(&mut self, window: AnyWindowHandle) -> RgbaImage {
        // Sizes that a part learns while it is drawn hold from the next time on.
        for _ in 0..3 {
            self.cx
                .update_window(window, |_, w, cx| w.render_frame(cx))
                .expect("the window is open");
            self.cx.run_until_parked();
        }
        self.cx.capture_screenshot(window).expect("the window is drawn")
    }
}

/// How many pixels differ; all of them for another size.
pub fn difference(a: &RgbaImage, b: &RgbaImage) -> usize {
    if a.dimensions() != b.dimensions() {
        return a.pixels().len().max(b.pixels().len());
    }
    a.pixels().zip(b.pixels()).filter(|(x, y)| x != y).count()
}

/// Compares a picture with `<folder>/<system>/<name>.png`. With `UPDATE_PICTURES=1` it stores the picture instead. A picture that differs
/// goes to `out`, the folder `CARGO_TARGET_TMPDIR` of the test program.
///
/// `None` when this system has no stored pictures: then nothing was compared.
#[expect(clippy::expect_used, reason = "a test ends at its first fault")]
#[must_use]
pub fn compare(folder: &Path, out: &Path, name: &str, now: &RgbaImage) -> Option<()> {
    let colors = now.pixels().map(|p| p.0).collect::<HashSet<_>>().len();
    assert!(colors > 64, "{name} has only {colors} colours: the window was not drawn");
    let folder = folder.join(std::env::consts::OS);
    let stored = folder.join(format!("{name}.png"));
    if std::env::var_os("UPDATE_PICTURES").is_some() {
        std::fs::create_dir_all(&folder).expect("the folder for pictures can be made");
        now.save(&stored).expect("the picture can be stored");
        println!("{}: stored", stored.display());
        return Some(());
    }
    if !folder.exists() {
        return None;
    }
    let old = image::open(&stored)
        .unwrap_or_else(|e| panic!("{}: {e}; UPDATE_PICTURES=1 stores it", stored.display()))
        .into_rgba8();
    let differs = difference(&old, now);
    if differs > 0 {
        let at = out.join(format!("{name}-now.png"));
        now.save(&at).expect("the picture can be stored");
        panic!("{name}: {differs} pixels differ; stored {}, now {}", stored.display(), at.display());
    }
    Some(())
}

/// The `main` of a test program that needs the main thread. It answers cargo-nextest and `cargo test` as Rust's own does: `--list` names the
/// tests, a name runs those that hold it, with `--exact` only that one.
pub fn run(tests: &[(&str, fn())]) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--list") {
        // No test here is ignored.
        if !has("--ignored") {
            tests.iter().for_each(|(name, _)| println!("{name}: test"));
        }
        return;
    }
    let wanted = args.iter().find(|a| !a.starts_with('-'));
    let chosen = |name: &str| wanted.is_none_or(|w| if has("--exact") { name == w } else { name.contains(w.as_str()) });
    for (name, test) in tests.iter().filter(|(name, _)| chosen(name)) {
        test();
        println!("test {name} ... ok");
    }
}
