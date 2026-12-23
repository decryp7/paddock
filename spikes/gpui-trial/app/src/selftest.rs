//! What only a real app can show: the system's tray icon and windows. Windows open behind the active app and take no focus;
//! the clicks come in where the system's would: tray events on the tray's channel, Close through `performClose:`.

use futures::channel::mpsc::UnboundedSender;
use gpui::{AnyWindowHandle, App, AsyncApp, Keystroke, Window, point, px};
use gpui_trial::commands::{ABOUT, Command};
use gpui_trial::dialogs::{blocking, ns_window};
use gpui_trial::events::Events;
use gpui_trial::pages;
use gpui_trial::shell::{Shell, run as command, save_now};
use gpui_trial::timeline::Timeline;
use gpui_trial::tray::{NativeTray, Tray, TrayEvent};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowOcclusionState, NSWindowStyleMask};
use objc2_foundation::{NSRect, NSSize};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A step that shows nothing new for this long is stuck. Steps take well under 100 ms.
const STUCK: Duration = Duration::from_secs(10);

type Outcome = Result<String, String>;

pub fn run(name: String, tray: Rc<NativeTray>, events: UnboundedSender<TrayEvent>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut t = Test {
            tray,
            events,
            cx: cx.clone(),
            place: None,
        };
        let result = match name.as_str() {
            "tray" => t.tray().await,
            "popover" => t.popover().await,
            "dialogs" => t.dialogs().await,
            "popout" => t.pop_out().await,
            "menus" => t.menus().await,
            "arrange" => t.arrange().await,
            "restart" => t.restart().await,
            "cost" => t.cost().await,
            "frames" => t.frames().await,
            other => Err(format!("no self-test {other}")),
        };
        let code = match result {
            Ok(m) => {
                println!("PASS {name}: {m}");
                0
            }
            Err(m) => {
                println!("FAIL {name}: {m}");
                1
            }
        };
        t.tray.remove();
        std::process::exit(code);
    })
    .detach();
}

/// How long one state is measured, in seconds; `TRIAL_SECONDS` makes a short try.
fn seconds() -> u64 {
    std::env::var("TRIAL_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(60)
}

/// Moves a page a little in every frame, and notes when the frame came.
fn move_on(id: &'static str, times: Rc<RefCell<Vec<Instant>>>, window: &mut Window, cx: &mut App) {
    let n = times.borrow().len();
    times.borrow_mut().push(Instant::now());
    let Some((_, view)) = pages::window(id, cx) else { return };
    if let Ok(page) = view.clone().downcast::<Events>() {
        page.update(cx, |p, cx| {
            p.follow = false;
            p.scroll.by(if n % 1200 < 600 { -45.0 } else { 45.0 });
            cx.notify();
        });
    } else if let Ok(page) = view.downcast::<Timeline>() {
        page.update(cx, |p, cx| {
            p.scroll.set_offset(point(px(0.0), px(-((n as f32 * 10.0) % 19_000.0))));
            cx.notify();
        });
    }
    window.on_next_frame(move |w, cx| move_on(id, times, w, cx));
}

/// The processor time this process has used.
fn cpu_seconds() -> f64 {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "cputime=", "-p", &std::process::id().to_string()])
        .output();
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    text.split(':')
        .fold(0.0, |sum, part| sum * 60.0 + part.parse::<f64>().unwrap_or(f64::NAN))
}

struct Test {
    tray: Rc<NativeTray>,
    events: UnboundedSender<TrayEvent>,
    cx: AsyncApp,
    place: Option<paddock_window::popover::Rect>,
}

/// The windows the system has for this process that are on the screen, by class.
fn system_windows() -> Vec<String> {
    let Some(main) = MainThreadMarker::new() else { return vec![] };
    let windows = NSApplication::sharedApplication(main).windows();
    windows
        .iter()
        .filter(|w| w.isVisible())
        .map(|w| w.class().name().to_string_lossy().into_owned())
        .collect()
}

fn ours(windows: &[String]) -> usize {
    windows.iter().filter(|w| !w.contains("StatusBar")).count()
}

fn memory_mb() -> u64 {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output();
    out.ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok())
        .unwrap_or(0)
        / 1024
}

impl Test {
    async fn until(&mut self, what: &str, mut ready: impl FnMut(&mut App) -> bool) -> Result<(), String> {
        let start = Instant::now();
        while !self.cx.update(&mut ready) {
            if start.elapsed() > STUCK {
                return Err(format!("stuck: {what}"));
            }
            self.cx.background_executor().timer(Duration::from_millis(5)).await;
        }
        Ok(())
    }

    fn main(&mut self) -> Option<AnyWindowHandle> {
        self.cx.update(|cx| cx.global::<Shell>().main().map(|(w, _)| *w))
    }

    fn native(&mut self, window: AnyWindowHandle) -> Option<Retained<NSWindow>> {
        self.cx
            .update(|cx| window.update(cx, |_, w: &mut Window, _| ns_window(w)).ok().flatten())
    }

    async fn main_open(&mut self) -> Result<Retained<NSWindow>, String> {
        self.until("the main window opens", |cx| {
            cx.global::<Shell>().main().is_some() && cx.windows().len() == 1
        })
        .await?;
        let main = self.main().ok_or("no main window")?;
        self.native(main).ok_or_else(|| "no system window".into())
    }

    /// The system still has the icon, and shows it where it was; without a screen the place is not measured.
    fn icon(&mut self) -> Result<(), String> {
        let (visible, template) = self.tray.native_state().ok_or("the tray icon is gone")?;
        let place = self.tray.rect();
        if !visible || !template || (self.place.is_some() && place != self.place) {
            return Err(format!(
                "the tray icon is not right: visible {visible}, template {template}, {:?} then {place:?}",
                self.place
            ));
        }
        Ok(())
    }

    /// Waits for the icon's place; `None` when the screen is off or locked.
    async fn find_place(&mut self) -> bool {
        let tray = self.tray.clone();
        // Not an error by itself: the caller says what it could not measure.
        let _ = self
            .until("the icon has its place", move |_| tray.rect().is_some_and(|r| r.x > 1.0))
            .await;
        self.place = self.tray.rect();
        self.place.is_some()
    }

    async fn tray(&mut self) -> Outcome {
        let cycles: usize = std::env::var("TRIAL_CYCLES").ok().and_then(|v| v.parse().ok()).unwrap_or(50);
        let mut native = self.main_open().await?;
        let on_screen = self.find_place().await;
        let (mut close, mut open) = (Duration::ZERO, Duration::ZERO);
        let mut memory = vec![];
        let began = Instant::now();
        for cycle in 1..=cycles {
            eprintln!("cycle {cycle} at {:?}", began.elapsed());
            let at = Instant::now();
            native.performClose(None);
            self.until("the window closes", |cx| cx.windows().is_empty()).await?;
            close = close.max(at.elapsed());
            drop(native);
            self.icon().map_err(|e| format!("cycle {cycle}, closed: {e}"))?;
            let left = ours(&system_windows());
            if left != 0 {
                return Err(format!("cycle {cycle}: {left} windows stay on the screen: {:?}", system_windows()));
            }
            let at = Instant::now();
            self.events
                .unbounded_send(TrayEvent::Menu("pd.show".into()))
                .map_err(|e| e.to_string())?;
            native = self.main_open().await?;
            open = open.max(at.elapsed());
            self.icon().map_err(|e| format!("cycle {cycle}, open: {e}"))?;
            if cycle == 1 || cycle % (cycles / 5) == 0 {
                memory.push(memory_mb());
            }
        }
        Ok(format!(
            "{cycles} cycles, the system keeps the icon after each step; its place on the screen: {}; slowest close {close:?}, slowest open {open:?}; memory MB at the first and each fifth: {memory:?}",
            if on_screen {
                format!("{:?}, never moved", self.place)
            } else {
                "NOT MEASURED, the screen is off or locked".into()
            }
        ))
    }

    async fn popover(&mut self) -> Outcome {
        self.main_open().await?;
        if !self.find_place().await {
            return Err("NOT MEASURED: the icon has no place, the screen is off or locked".into());
        }
        let icon = self.place.ok_or("no icon")?;
        self.events.unbounded_send(TrayEvent::Click).map_err(|e| e.to_string())?;
        self.until("the popover opens", |cx| cx.global::<Shell>().popover().is_some())
            .await?;
        let popover = self.cx.update(|cx| cx.global::<Shell>().popover()).ok_or("no popover")?;
        let native = self.native(popover).ok_or("no system window")?;
        let f = native.frame();
        let screen = native.screen().ok_or("the popover is on no screen")?.frame();
        let top = screen.size.height - f.origin.y - f.size.height;
        let middle = f.origin.x + f.size.width / 2.0;
        let gap = top - (icon.y + icon.h);
        let off = middle - (icon.x + icon.w / 2.0);
        let level = native.level();
        self.events.unbounded_send(TrayEvent::Click).map_err(|e| e.to_string())?;
        self.until("the popover closes", |cx| cx.windows().len() == 1).await?;
        let edge = f.origin.x + f.size.width > screen.size.width - 8.0;
        let text = format!(
            "icon {icon:?}, popover left {} top {top}, gap {gap}, off centre {off}, at the edge {edge}, level {level}",
            f.origin.x
        );
        if !(0.0..=14.0).contains(&gap) || (off.abs() > 2.0 && !edge) {
            Err(text)
        } else {
            Ok(text)
        }
    }

    async fn dialogs(&mut self) -> Outcome {
        let parent = self.main_open().await?;
        let main = self.main().ok_or("no main window")?;
        let mut seen = vec![];
        // The parent in the middle and in each corner: the dialog stays on its screen and over it.
        let screen = parent.screen().ok_or("no screen")?.visibleFrame();
        let size = parent.frame().size;
        let (r, t) = (
            screen.origin.x + screen.size.width - size.width,
            screen.origin.y + screen.size.height - size.height,
        );
        for (x, y) in [
            (screen.origin.x + 200.0, screen.origin.y + 100.0),
            (screen.origin.x, t),
            (r, t),
            (r, screen.origin.y),
        ] {
            parent.setFrameOrigin(at(x, y));
            self.cx.background_executor().timer(Duration::from_millis(50)).await;
            self.cx.update(|cx| command(&Command::new(ABOUT), cx));
            self.until("the dialog opens", move |cx| {
                blocking(main.window_id(), cx).is_some() && cx.windows().len() == 2
            })
            .await?;
            // The window takes the height of its content in its first frames.
            self.cx.background_executor().timer(Duration::from_millis(150)).await;
            let dialog = self.cx.update(|cx| blocking(main.window_id(), cx)).ok_or("no dialog")?;
            let native = self.native(dialog).ok_or("no system window")?;
            let (d, p) = (native.frame(), parent.frame());
            let inside = d.origin.x >= p.origin.x && d.origin.x + d.size.width <= p.origin.x + p.size.width;
            let child = native.parentWindow().is_some_and(|w| w.windowNumber() == parent.windowNumber());
            if !inside || !child || native.screen() != parent.screen() {
                return Err(format!("parent {p:?}, dialog {d:?}, inside {inside}, child {child}"));
            }
            seen.push(format!("{}x{}", d.size.width, d.size.height));
            parent.performClose(None);
            self.cx.background_executor().timer(Duration::from_millis(30)).await;
            if self.cx.update(|cx| cx.windows().len()) != 2 {
                return Err("the blocked window closed".into());
            }
            let key = if seen.len() % 2 == 0 { "enter" } else { "escape" };
            let key = Keystroke::parse(key).map_err(|e| e.to_string())?;
            let sent = self.cx.update(|cx| dialog.update(cx, |_, w, cx| w.dispatch_keystroke(key, cx)));
            sent.map_err(|e| e.to_string())?;
            self.until("the dialog closes", |cx| cx.windows().len() == 1).await?;
        }
        Ok(format!(
            "4 parent places; dialog sizes {seen:?}; over the parent, its child window, parent's Close refused, Escape and Enter close it"
        ))
    }

    async fn pop_out(&mut self) -> Outcome {
        self.main_open().await?;
        let bench = self
            .cx
            .update(|cx| cx.global::<Shell>().main().map(|(_, b)| b.clone()))
            .ok_or("no workbench")?;
        for round in 1..=20 {
            self.cx.update(|cx| command(&Command::new("view.pop-out:live"), cx));
            let b = bench.clone();
            self.until("the live view pops out", move |cx| b.read(cx).window_of("live", cx).is_some())
                .await?;
            let window = self.cx.update(|cx| bench.read(cx).window_of("live", cx)).ok_or("no window")?;
            let native = self.native(window).ok_or("no system window")?;
            if !native.isVisible() {
                return Err(format!("round {round}: the window is not on the screen"));
            }
            self.cx.background_executor().timer(Duration::from_millis(120)).await;
            native.performClose(None);
            let b = bench.clone();
            self.until("the live view is docked", move |cx| {
                b.read(cx).where_is("live", cx) == "dock" && cx.windows().len() == 1
            })
            .await?;
        }
        Ok("20 rounds out and back through the window's Close button".into())
    }

    /// The menu bar the system has, and a pick in it: the item's own action runs, as after a click.
    async fn menus(&mut self) -> Outcome {
        self.main_open().await?;
        let main = MainThreadMarker::new().ok_or("not on the main thread")?;
        let bar = NSApplication::sharedApplication(main).mainMenu().ok_or("no menu bar")?;
        let mut seen = vec![];
        let mut dark = None;
        for i in 0..bar.numberOfItems() {
            let Some(menu) = bar.itemAtIndex(i).and_then(|m| m.submenu()) else {
                continue;
            };
            seen.push(format!("{} ({})", menu.title(), menu.numberOfItems()));
            for k in 0..menu.numberOfItems() {
                if let Some(item) = menu.itemAtIndex(k)
                    && item.title().to_string() == "Dark theme"
                {
                    dark = Some((menu.clone(), k, item.keyEquivalent().to_string(), item.state()));
                }
            }
        }
        let (menu, at, key, state) = dark.ok_or(format!("no Dark theme item in {seen:?}"))?;
        let before = self.cx.update(|cx| gpui_trial::theme::pd(cx).surface_1);
        menu.performActionForItemAtIndex(at);
        self.until("the menu item changes the theme", move |cx| {
            gpui_trial::theme::pd(cx).surface_1 != before
        })
        .await?;
        Ok(format!(
            "{seen:?}; Dark theme: key {key}, state {state}, its action changed the theme"
        ))
    }

    /// Opens a page alone: the main window is taken off the screen and its live view folded away, so that only the page works.
    async fn page_alone(&mut self, id: &'static str) -> Result<(AnyWindowHandle, Retained<NSWindow>), String> {
        let main = self.main_open().await?;
        self.cx.update(|cx| {
            // Once: with a second page the main window is off the screen already.
            if main.isVisible() {
                command(&Command::new("view.auto-hide:live"), cx);
            }
            command(&Command::new(format!("page.open:{id}")), cx);
        });
        self.until("the page opens", move |cx| pages::window(id, cx).is_some()).await?;
        let window = self.cx.update(|cx| pages::window(id, cx)).ok_or("no page")?.0;
        let native = self.native(window).ok_or("no system window")?;
        main.orderOut(None);
        // Above other programs' windows, without the focus: what follows needs the page to be seen.
        native.setLevel(3);
        self.cx.background_executor().timer(Duration::from_secs(3)).await;
        Ok((window, native))
    }

    /// Waits until macOS sees the window, or does not; the facts when that does not come.
    async fn seen(&mut self, window: &NSWindow, visible: bool, state: &str) -> Result<(), String> {
        let now = |w: &NSWindow| w.occlusionState().contains(NSWindowOcclusionState::Visible);
        if self.until(state, |_| now(window) == visible).await.is_ok() {
            return Ok(());
        }
        Err(format!(
            "NOT MEASURED: macOS does not see the window as {state}: frame {:?}, on screen {}, on the Space in front {}, its display {:?}",
            window.frame(),
            window.isVisible(),
            window.isOnActiveSpace(),
            window.screen().map(|s| s.frame())
        ))
    }

    /// The CPU of the dashboard at one update a second: seen, covered by another window, and minimised. Each number is printed at once.
    async fn cost(&mut self) -> Outcome {
        let (_, page) = self.page_alone("dyno").await?;
        let mut missing = 0;
        for (state, visible) in [("visible", true), ("covered", false), ("minimised", false)] {
            let cover = if state == "covered" { Some(cover(&page)?) } else { None };
            if state == "minimised" {
                page.miniaturize(None);
            }
            if let Err(why) = self.seen(&page, visible, state).await {
                println!("cost {state}: {why}");
                missing += 1;
            } else {
                self.cx.background_executor().timer(Duration::from_secs(5)).await;
                let (from, start) = (cpu_seconds(), Instant::now());
                self.cx.background_executor().timer(Duration::from_secs(seconds())).await;
                let part = (cpu_seconds() - from) / start.elapsed().as_secs_f64() * 100.0;
                // The state held to the end: otherwise the number is of something else.
                match self.seen(&page, visible, state).await {
                    Ok(()) => println!("cost {state}: {part:.2}% of a core, {} MB", memory_mb()),
                    Err(why) => {
                        println!("cost {state}: {why}");
                        missing += 1;
                    }
                }
            }
            if let Some(c) = cover {
                c.orderOut(None);
            }
        }
        if missing > 0 {
            return Err(format!("{missing} of 3 states NOT MEASURED"));
        }
        Ok("3 states".into())
    }

    /// The time between the frames the display shows, while the table and the timeline move in every one.
    async fn frames(&mut self) -> Outcome {
        for id in ["events", "timeline"] {
            let (window, page) = self.page_alone(id).await?;
            self.seen(&page, true, "visible").await?;
            let times = Rc::new(RefCell::new(vec![]));
            let t = times.clone();
            self.cx
                .update(|cx| window.update(cx, |_, w, cx| move_on(id, t, w, cx)))
                .map_err(|e| e.to_string())?;
            let time = Duration::from_secs(seconds() / 3);
            self.cx.background_executor().timer(time).await;
            self.seen(&page, true, "visible").await?;
            let mut gaps: Vec<_> = times
                .borrow()
                .windows(2)
                .map(|w: &[Instant]| (w[1] - w[0]).as_secs_f64() * 1000.0)
                .collect();
            gaps.sort_by(f64::total_cmp);
            let at = |p: f64| gaps.get((gaps.len() as f64 * p) as usize).copied().unwrap_or(f64::NAN);
            println!(
                "frames {id}: {} in {time:?}, ms between two: median {:.1}, p95 {:.1}, p99 {:.1}; {} over 17.5",
                gaps.len(),
                at(0.5),
                at(0.95),
                at(0.99),
                gaps.iter().filter(|g| **g > 17.5).count()
            );
            // The next page starts as this one did: with the main window only.
            self.cx
                .update(|cx| window.update(cx, |_, w, _| w.remove_window()))
                .map_err(|e| e.to_string())?;
        }
        Ok("2 pages".into())
    }

    /// Puts views everywhere a view can be, for the restarts.
    async fn arrange(&mut self) -> Outcome {
        self.main_open().await?;
        for c in [
            "view.split:live",
            "view.float:notes",
            "view.auto-hide:explorer",
            "view.pop-out:output",
        ] {
            self.cx.update(|cx| command(&Command::new(c), cx));
            self.cx.background_executor().timer(Duration::from_millis(200)).await;
        }
        self.print_layout().await
    }

    /// Prints the layout as it stands after a start; the script compares the runs.
    async fn restart(&mut self) -> Outcome {
        self.until("the windows open", |cx| {
            cx.global::<Shell>().main().is_some() && cx.windows().len() == 2
        })
        .await?;
        self.print_layout().await
    }

    async fn print_layout(&mut self) -> Outcome {
        self.cx.background_executor().timer(Duration::from_millis(700)).await;
        let saved = self.cx.update(|cx| {
            save_now(cx);
            let (_, bench) = cx.global::<Shell>().main().cloned()?;
            serde_json::to_string(&bench.read(cx).save(cx)).ok()
        });
        println!("LAYOUT {}", saved.ok_or("no layout")?);
        Ok("saved".into())
    }
}

/// An empty system window over another one. It is larger and has square corners: through the round corners of a window of the same
/// size macOS still sees the one below, and never calls it covered.
fn cover(over: &NSWindow) -> Result<Retained<NSWindow>, String> {
    let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    let (f, more) = (over.frame(), 40.0);
    let frame = NSRect::new(
        at(f.origin.x - more, f.origin.y - more),
        NSSize::new(f.size.width + 2.0 * more, f.size.height + 2.0 * more),
    );
    // SAFETY: a plain window that Rust owns: it is not released when it closes.
    let window = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    window.setLevel(over.level() + 1);
    window.setIgnoresMouseEvents(true);
    window.orderFrontRegardless();
    Ok(window)
}

fn at(x: f64, y: f64) -> objc2_foundation::NSPoint {
    objc2_foundation::NSPoint::new(x, y)
}
