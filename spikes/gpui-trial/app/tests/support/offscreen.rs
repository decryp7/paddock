//! The whole app without a screen, drawn by the graphics card; shared by the picture test and the measurements.

use gpui::{AnyWindowHandle, HeadlessAppContext};
use gpui_trial::commands::Command;
use gpui_trial::shell::{Config, Shell, run, start};
use gpui_trial::tray::FakeTray;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// The whole app, drawing off the screen, with a folder of its own.
pub struct Offscreen {
    pub cx: HeadlessAppContext,
    pub main: AnyWindowHandle,
    pub data: std::path::PathBuf,
    /// The folder belongs to the caller (the crash test's parent): it is not removed.
    keep: bool,
}

impl Drop for Offscreen {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Offscreen {
    #[allow(dead_code)]
    pub fn start(commands: &[&str]) -> Self {
        let data = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("picture-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let mut app = Self::start_in(&data, Rc::new(|_| {}), commands);
        app.keep = false;
        app
    }

    /// The same in a folder of the caller's, with what the app tells the user (a start after a crash tells it) handed to `tell`.
    pub fn start_in(data: &Path, tell: Rc<dyn Fn(&str)>, commands: &[&str]) -> Self {
        let data = data.to_path_buf();
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(gpui_trial::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        let (_events, received) = futures::channel::mpsc::unbounded();
        let config = Config {
            data: data.clone(),
            tray: Rc::new(FakeTray::default()),
            tell,
            events: received,
            foreground: false,
            hidden: false,
        };
        cx.update(|cx| start(config, cx)).unwrap();
        cx.run_until_parked();
        let main = cx.update(|cx| cx.global::<Shell>().main().unwrap().0);
        let mut app = Self { cx, main, data, keep: true };
        commands.iter().for_each(|c| app.command(c));
        app
    }

    /// Through the window: only then does GPUI run what a command defers.
    pub fn command(&mut self, c: &str) {
        self.cx.update_window(self.main, |_, _, cx| run(&Command::new(c), cx)).unwrap();
        self.cx.run_until_parked();
    }

    /// Opens a page of the app in this size.
    #[allow(dead_code)]
    pub fn page(&mut self, id: &str, width: f32, height: f32) -> (AnyWindowHandle, gpui::AnyView) {
        self.command(&format!("page.open:{id}"));
        let (window, view) = self.cx.update(|cx| gpui_trial::pages::window(id, cx)).unwrap();
        self.cx
            .update_window(window, |_, w, _| w.resize(gpui::size(gpui::px(width), gpui::px(height))))
            .unwrap();
        // GPUI's test window tells nobody of a resize; a report of its scale carries the size with it.
        self.cx.simulate_window_scale_factor_change(window, 2.0);
        self.cx.run_until_parked();
        (window, view)
    }
}
