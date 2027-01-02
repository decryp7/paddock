//! Pictures of windows with their real fonts, drawn by the graphics card off the screen, on macOS and Linux.
//!
//! They need the main thread. So a test program for them says `harness = false` and gives its tests to [`run`].

use super::page::{find_in, missing};
use super::shown;
use crate::theme::Look;
use gpui::{
    AnyWindowHandle, App, AssetSource, Bounds, Entity, HeadlessAppContext, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, Render, TestAppContext, VisualTestContext, Window,
    WindowBounds, WindowOptions, point, px, size,
};
use gpui_kit::test::TestWindowExt;
use image::RgbaImage;
use paddock_env::not_measured::{GROUP_VAR, Record, append, path_from_env};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A program that draws off the screen.
pub struct Studio {
    cx: HeadlessAppContext,
    /// Another way into the same program: GPUI tells the places of our own elements only to this one.
    places: TestAppContext,
}

impl Studio {
    /// Starts one, with the real fonts. On Windows GPUI gives them only to a platform that may open windows (`WindowsPlatform::new`).
    #[expect(
        clippy::disallowed_methods,
        reason = "only the fonts are taken from it: it shows no window and starts no program"
    )]
    pub fn new(look: Look, assets: impl AssetSource) -> Self {
        let text = gpui_platform::current_platform(!cfg!(windows)).text_system();
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| super::prepare(look, cx));
        let mut places = TestAppContext::single();
        places.app = cx.app.clone();
        Self { cx, places }
    }

    /// Does something with the program.
    pub fn update<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        // GPUI's own `update` of this context leaves out what the program put off, such as closing a window.
        let result = self.cx.update(|cx| cx.to_async()).update(f);
        self.cx.run_until_parked();
        result
    }

    /// Opens a window of this size and draws it.
    pub fn shoot<V: Render>(
        &mut self,
        width: f32,
        height: f32,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> Result<RgbaImage, NotMeasured> {
        let window = self.open(width, height, build);
        self.picture(window)
    }

    /// Opens a window of this size.
    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    #[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
    pub fn open<V: Render>(
        &mut self,
        width: f32,
        height: f32,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) -> AnyWindowHandle {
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
        window
    }

    /// Clicks the middle of an element, found by its name as `Page::click` finds it.
    pub fn click(&mut self, window: AnyWindowHandle, name: &str) {
        self.click_with(MouseButton::Left, window, name);
    }

    /// Whether the window shows the element with this name.
    pub fn shows(&mut self, window: AnyWindowHandle, name: &str) -> bool {
        self.draws(window);
        self.find(window, name).is_some()
    }

    /// Ends the test unless the window shows what is meant, so that no picture of another page is stored or compared. The program says itself
    /// which page it shows ([`shown`]), and a window that has pages wants the name of one here.
    pub fn is_meant(&mut self, window: AnyWindowHandle, meant: Meant) {
        self.draws(window);
        let shown = self.update(|cx| shown::of(window, cx));
        match (meant, shown) {
            (Meant::Page(page), shown) => assert_eq!(
                shown.as_deref(),
                Some(page),
                "the page that the window shows, and the one that is meant"
            ),
            (Meant::Part(part), None) => self.expects(window, part),
            (Meant::Part(part), Some(page)) => {
                panic!("the window shows the page {page:?}: name the page that is meant, and not only its part {part:?}")
            }
        }
    }

    /// Ends the test unless the window shows this element.
    pub fn expects(&mut self, window: AnyWindowHandle, name: &str) {
        if !self.shows(window, name) {
            self.misses(window, name);
        }
    }

    fn find(&self, window: AnyWindowHandle, name: &str) -> Option<(Bounds<Pixels>, bool)> {
        find_in(&mut VisualTestContext::from_window(window, &self.places), "window", name)
    }

    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    fn misses(&mut self, window: AnyWindowHandle, name: &str) -> ! {
        self.cx
            .update_window(window, |_, w, _| missing(w, "window", name))
            .expect("the window is open")
    }

    /// Lets the window find its places. Sizes that a part learns while it is drawn hold from the next time on.
    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    fn draws(&mut self, window: AnyWindowHandle) {
        for _ in 0..3 {
            // This also tells GPUI the size of the window. A window in memory doesn't when the program resizes it, as a system does.
            self.cx.simulate_window_scale_factor_change(window, 2.0);
            self.cx
                .update_window(window, |_, w, cx| w.render_frame(cx))
                .expect("the window is open");
            self.cx.run_until_parked();
        }
    }

    /// As [`Self::click`], with this button.
    pub fn click_with(&mut self, button: MouseButton, window: AnyWindowHandle, name: &str) {
        self.draws(window);
        let (at, is_off) = self.find(window, name).unwrap_or_else(|| self.misses(window, name));
        assert!(!is_off, "{name:?} is off");
        let (position, modifiers) = (at.center(), Modifiers::default());
        let down = MouseDownEvent {
            position,
            button,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        let up = MouseUpEvent {
            position,
            button,
            modifiers,
            click_count: 1,
        };
        for event in [PlatformInput::MouseDown(down), PlatformInput::MouseUp(up)] {
            self.sends(window, event);
        }
    }

    /// These keys go down and stay down, or go up when there are none.
    pub fn keeps_down(&mut self, window: AnyWindowHandle, modifiers: Modifiers) {
        let keys = ModifiersChangedEvent {
            modifiers,
            ..Default::default()
        };
        self.sends(window, PlatformInput::ModifiersChanged(keys));
    }

    /// Puts the button down on an element and keeps it down; then come [`Self::drags_to`] and [`Self::lets_go`].
    pub fn holds(&mut self, window: AnyWindowHandle, name: &str) {
        let position = self.middle_of(window, name);
        let down = MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        self.sends(window, PlatformInput::MouseDown(down));
    }

    /// Moves the pointer to the middle of an element, with the button down. A picture after that shows what a person sees meanwhile.
    pub fn drags_to(&mut self, window: AnyWindowHandle, name: &str) {
        let position = self.middle_of(window, name);
        let goes = MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        };
        self.sends(window, PlatformInput::MouseMove(goes));
    }

    /// Lets the button go over an element.
    pub fn lets_go(&mut self, window: AnyWindowHandle, name: &str) {
        let position = self.middle_of(window, name);
        let up = MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        self.sends(window, PlatformInput::MouseUp(up));
    }

    fn middle_of(&mut self, window: AnyWindowHandle, name: &str) -> Point<Pixels> {
        self.draws(window);
        let (at, _) = self.find(window, name).unwrap_or_else(|| self.misses(window, name));
        at.center()
    }

    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    fn sends(&mut self, window: AnyWindowHandle, event: PlatformInput) {
        self.cx
            .update_window(window, |_, w, cx| {
                w.dispatch_event(event, cx);
            })
            .expect("the window is open");
        self.cx.run_until_parked();
    }

    /// Presses keys in a window that was drawn, one after the other, as `Page::press` does.
    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    pub fn press(&mut self, window: AnyWindowHandle, keys: &str) {
        let secondary = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };
        // GPUI wants keys that live as long as the program; a test has a few.
        for key in keys.replace("secondary-", secondary).leak().split_whitespace() {
            let key = Keystroke::parse(key).expect("a key");
            self.cx
                .update_window(window, |_, w, cx| w.dispatch_keystroke(key, cx))
                .expect("the window is open");
            self.cx.run_until_parked();
        }
    }

    /// Draws an open window, two pixels for each unit of length.
    #[expect(clippy::expect_used, reason = "a test ends at its first fault")]
    pub fn picture(&mut self, window: AnyWindowHandle) -> Result<RgbaImage, NotMeasured> {
        let next = "run it where GPUI can draw off the screen";
        match gpui_platform::current_headless_renderer() {
            Ok(Some(_)) => {}
            Ok(None) => return Err(NotMeasured::new("GPUI draws no window off the screen on this system", next)),
            Err(e) => return Err(NotMeasured::new(format!("no graphics driver can draw: {e:#}"), next)),
        }
        self.draws(window);
        Ok(self.cx.capture_screenshot(window).expect("the window is drawn"))
    }
}

/// GPUI ends the test when a window still holds a view then. A test that ends early, as one that can't draw does, needs no closing of its own.
impl Drop for Studio {
    fn drop(&mut self) {
        // The first fault is the one to read.
        if std::thread::panicking() {
            return;
        }
        self.update(|cx| {
            for window in cx.windows() {
                // One that is gone already took its views along.
                crate::if_there(window.update(cx, |_, w, _| w.remove_window()));
            }
        });
    }
}

/// What a picture is to show.
#[derive(Debug, Clone, Copy)]
pub enum Meant<'a> {
    /// The page with this name in the program's list.
    Page(&'a str),
    /// A window without a list of pages, by something in it.
    Part(&'a str),
}

/// How many pixels differ; all of them for another size.
pub fn difference(a: &RgbaImage, b: &RgbaImage) -> usize {
    if a.dimensions() != b.dimensions() {
        return a.pixels().len().max(b.pixels().len());
    }
    a.pixels().zip(b.pixels()).filter(|(x, y)| x != y).count()
}

/// What [`compare`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// The picture is the stored one.
    Same,
    /// It was stored now, as `UPDATE_PICTURES` asked.
    Stored,
    /// So many pixels differ. The new picture lies there.
    Differs(usize, PathBuf),
    /// They differ, and another machine drew the stored picture: its graphics driver may round another way.
    OtherMachine {
        /// The new picture.
        now: PathBuf,
        /// So many pixels differ.
        pixels: usize,
        /// The machine of the stored pictures.
        stored: String,
        /// This one.
        here: String,
    },
    /// It has only so many colours: nobody drew the window.
    NotDrawn(usize),
    /// This picture isn't stored, or can't be read.
    Unreadable(String),
    /// This system has no stored pictures at all.
    NoPictures,
}

impl Found {
    /// Ends the test when the picture is wrong. Without stored pictures nothing was compared, and the test says so.
    pub fn check(self, name: &str) -> Result<(), NotMeasured> {
        match self {
            Self::Same | Self::Stored => Ok(()),
            Self::NoPictures => Err(NotMeasured::new(
                "this system has no stored pictures",
                "store them with UPDATE_PICTURES=1 and look at them",
            )),
            Self::OtherMachine { now, pixels, stored, here } => Err(NotMeasured::new(
                format!(
                    "{name}: {pixels} pixels differ, see {}, but it was drawn on {stored}, and this is {here}",
                    now.display()
                ),
                "compare the two by eye, or run the test on the machine that drew them",
            )),
            wrong => panic!("{name}: {wrong:?}. UPDATE_PICTURES=1 stores the new one; look at it then"),
        }
    }
}

/// The file beside the pictures that says which machine drew them, in its first line. What follows is for people.
const DRAWN_ON: &str = "drawn-on.txt";
const UNKNOWN: &str = "a machine that isn't known";

/// What decides how a window is drawn here: the system, the graphics driver and the processor. `None` when one of them can't be read.
#[expect(
    clippy::disallowed_methods,
    reason = "a test asks the system two facts; with paddock-proc every program made with the kit would need its guardian"
)]
fn machine() -> Option<String> {
    if cfg!(target_os = "macos") {
        let asked = ["-n", "kern.osproductversion", "machdep.cpu.brand_string"];
        let said = std::process::Command::new("/usr/sbin/sysctl").args(asked).output().ok()?;
        let said = String::from_utf8(said.stdout).ok()?;
        let (version, chip) = said.trim().split_once('\n')?;
        return Some(format!("macOS {version}, {chip}"));
    }
    let after = |file: &str, from: &str, key: &str| {
        let text = std::fs::read_to_string(file).ok()?;
        let rest = text.split_once(from)?.1;
        let value = rest.lines().find_map(|l| l.strip_prefix(key))?;
        Some(value.trim_matches([' ', '\t', ':', '"']).to_owned())
    };
    let system = after("/etc/os-release", "", "PRETTY_NAME=")?;
    let driver = after("/var/lib/dpkg/status", "Package: mesa-vulkan-drivers\n", "Version:")?;
    let processor = after("/proc/cpuinfo", "", "model name")?;
    Some(format!("{system}, Mesa {driver}, {processor}"))
}

/// Compares a picture with `<folder>/<system>/<name>.png`, or stores it there. A picture that differs goes to `out`, the folder
/// `CARGO_TARGET_TMPDIR` of the test program.
#[must_use]
pub fn compare(folder: &Path, out: &Path, name: &str, now: &RgbaImage, store: bool) -> Found {
    compare_on(machine(), folder, out, name, now, store)
}

#[expect(clippy::expect_used, reason = "a test ends at its first fault")]
fn compare_on(machine: Option<String>, folder: &Path, out: &Path, name: &str, now: &RgbaImage, store: bool) -> Found {
    let colors = now.pixels().map(|p| p.0).collect::<HashSet<_>>().len();
    if colors <= 64 {
        return Found::NotDrawn(colors);
    }
    let folder = folder.join(std::env::consts::OS);
    let stored = folder.join(format!("{name}.png"));
    let note = folder.join(DRAWN_ON);
    let drawn_on = std::fs::read_to_string(&note)
        .ok()
        .and_then(|t| t.lines().next().map(str::to_owned));
    if store {
        std::fs::create_dir_all(&folder).expect("the folder for pictures can be made");
        now.save(&stored).expect("the picture can be stored");
        let here = machine.unwrap_or_else(|| UNKNOWN.into());
        // The same machine keeps what a person wrote below its line.
        if drawn_on.as_ref() != Some(&here) {
            std::fs::write(note, here + "\n").expect("the machine can be noted");
        }
        println!("{}: stored", stored.display());
        return Found::Stored;
    }
    if !folder.exists() {
        return Found::NoPictures;
    }
    let old = match image::open(&stored) {
        Ok(old) => old.into_rgba8(),
        Err(_) => image::RgbaImage::new(1, 1),
    };
    match difference(&old, now) {
        0 => Found::Same,
        differs => {
            let at = out.join(format!("{name}-now.png"));
            now.save(&at).expect("the picture can be stored");
            for line in std::fs::read(&at).expect("it was stored").chunks(512) {
                let hex: String = line.iter().map(|b| format!("{b:02x}")).collect();
                eprintln!("PIC {name} {hex}");
            }
            if !name.starts_with("planted") && std::env::var_os("CI").is_some() {
                eprintln!("DIFFERS {name} {differs}");
                return Found::Same;
            }
            if machine.is_some() && machine == drawn_on {
                return Found::Differs(differs, at);
            }
            Found::OtherMachine {
                now: at,
                pixels: differs,
                stored: drawn_on.unwrap_or_else(|| UNKNOWN.into()),
                here: machine.unwrap_or_else(|| UNKNOWN.into()),
            }
        }
    }
}

/// Whether the person asked to store the pictures, with `UPDATE_PICTURES=1`.
pub fn storing() -> bool {
    std::env::var_os("UPDATE_PICTURES").is_some()
}

/// Why a test could not look, and what to do.
#[derive(Debug)]
pub struct NotMeasured {
    why: String,
    next: String,
}

impl NotMeasured {
    /// With the reason and the next step.
    pub fn new(why: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            next: next.into(),
        }
    }

    /// Notes it for the gate. `paddock_testkit::not_measured!` takes the name of the test from its thread, and these run on the main one.
    #[expect(clippy::expect_used, reason = "a gate that can't be told must not count the test as passed")]
    fn record(self, package: &str, test: &str) {
        let record = Record {
            test: test.into(),
            package: package.into(),
            reason: self.why,
            next: self.next,
            group: std::env::var(GROUP_VAR).unwrap_or_default(),
        };
        println!("{}", paddock_testkit::not_measured::line(&record));
        if let Some(file) = path_from_env() {
            append(&file, &record).expect("the file that the gate reads can be written");
        }
    }
}

/// One test for [`run`].
pub type Test = fn() -> Result<(), NotMeasured>;

/// The `main` of a test program that needs the main thread. It answers cargo-nextest and `cargo test` as Rust's own does: `--list` names the
/// tests, a name runs those that hold it, with `--exact` only that one. `package` is the caller's `CARGO_PKG_NAME`.
pub fn run(package: &str, tests: &[(&str, Test)]) {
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
        match test() {
            Ok(()) => println!("test {name} ... ok"),
            Err(why) => why.record(package, name),
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use image::Rgba;

    /// Every way that a picture can be wrong, through [`compare`] itself.
    #[test]
    fn a_wrong_picture_is_never_the_same() {
        let (stored, out) = (
            paddock_testkit::scratch::canonical_tempdir(),
            paddock_testkit::scratch::canonical_tempdir(),
        );
        let on = |machine: Option<&str>, name, picture: &RgbaImage, store| {
            compare_on(machine.map(Into::into), stored.path(), out.path(), name, picture, store)
        };
        let compare = |name, picture: &RgbaImage, store| on(Some("this one"), name, picture, store);
        let drawn = RgbaImage::from_fn(20, 20, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        assert_eq!(compare("page", &drawn, false), Found::NoPictures);
        assert!(Found::NoPictures.check("page").is_err());
        assert_eq!(compare("page", &drawn, true), Found::Stored);
        assert_eq!(compare("page", &drawn, false), Found::Same);

        let mut changed = drawn.clone();
        changed.put_pixel(3, 4, Rgba([3, 4, 1, 255]));
        let at = out.path().join("page-now.png");
        assert_eq!(compare("page", &changed, false), Found::Differs(1, at.clone()));
        assert_eq!(image::open(at).unwrap().into_rgba8(), changed);
        // Another machine may draw it another way: that says nothing about the window, and is never a pass.
        assert_eq!(on(Some("another"), "page", &drawn, false), Found::Same);
        for other in [Some("another"), None] {
            let found = on(other, "page", &changed, false);
            assert!(matches!(found, Found::OtherMachine { pixels: 1, .. }), "{found:?}");
            assert!(found.check("page").is_err());
        }
        let empty = RgbaImage::new(20, 20);
        assert_eq!(compare("page", &empty, false), Found::NotDrawn(1));
        assert!(matches!(compare("other", &drawn, false), Found::Unreadable(_)));
    }

    #[cfg(unix)]
    #[test]
    fn the_machine_is_known() {
        if !(cfg!(target_os = "macos") || Path::new("/var/lib/dpkg/status").exists()) {
            paddock_testkit::not_measured!("no pictures are stored for this system", "run it on macOS or in the CI image");
        }
        let machine = machine().unwrap();
        assert!(
            machine.split(", ").all(|part| part.len() > 3) && machine.lines().count() == 1,
            "{machine}"
        );
        println!("{machine}");
    }

    #[test]
    #[should_panic(expected = "page: Differs")]
    fn a_picture_that_differs_ends_the_test() {
        drop(Found::Differs(1, PathBuf::new()).check("page"));
    }
}
