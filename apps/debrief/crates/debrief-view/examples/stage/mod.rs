//! The window that the examples measure and draw.

use debrief_view::timeline::page::Timeline;
use debrief_view::timeline::prepared::{Delay, Prepared};
use gpui::test::TestWindowExt as _;
use gpui::test_support::pictures::Studio;
use gpui::theme::Look;
use gpui::{AnyWindowHandle, AppContext as _, Context, Entity};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

/// A frame at 120 Hz.
const FRAME: Duration = Duration::from_micros(8_333);
/// The names take 200 points and the head 50, so 1,000 points and 50 lanes are left.
const WIDE: f32 = 1_200.0;
const HIGH: f32 = 950.0;

/// A timeline with its stand-in for the store, in a window in memory.
pub struct Stage {
    pub studio: Studio,
    pub window: AnyWindowHandle,
    pub line: Entity<Timeline>,
    pub store: Prepared,
}

impl Stage {
    pub fn new(look: Look, prepare: impl FnOnce(&Prepared)) -> Self {
        let mut studio = Studio::new(look, ());
        let store = Prepared::new(Delay::After(Duration::from_millis(50)));
        prepare(&store);
        let (source, kept) = (store.clone(), Rc::new(RefCell::new(None)));
        let keep = kept.clone();
        let window = studio.open(WIDE, HIGH, move |_, cx| {
            let line = cx.new(|cx| Timeline::new(source, cx));
            *keep.borrow_mut() = Some(line.clone());
            line
        });
        let line = kept.borrow_mut().take().expect("the timeline was made");
        Self {
            studio,
            window,
            line,
            store,
        }
    }

    pub fn with<R>(&mut self, f: impl FnOnce(&mut Timeline, &mut Context<Timeline>) -> R) -> R {
        let line = self.line.clone();
        self.studio.update(|cx| line.update(cx, f))
    }

    pub fn draw(&mut self) {
        let window = self.window;
        self.studio
            .update(|cx| window.update(cx, |_, w, cx| w.render_frame(cx)).expect("the window is open"));
    }

    /// The time of a frame goes by, and answers that are due come in.
    pub fn wait(&mut self) {
        // Outside of the program's own turn: what is due runs at once, and it takes a turn of its own.
        let executor = self.studio.update(|cx| cx.background_executor().clone());
        executor.advance_clock(FRAME);
        self.studio.update(|_| ());
    }

    pub fn settle(&mut self) {
        self.store.delay.set(Delay::After(Duration::from_millis(50)));
        for _ in 0..200 {
            self.wait();
            self.draw();
        }
    }

    pub fn picture(&mut self, folder: &Path, name: &str) {
        match self.studio.picture(self.window) {
            Ok(picture) => picture.save(folder.join(format!("{name}.png"))).expect("the picture is saved"),
            Err(why) => println!("no picture of {name}: {why:?}"),
        }
    }
}
