//! What only a real, running program can show on Linux, by the system's own protocols: windows on an X11 or a Wayland server, the
//! tray on the session bus. The same names as the macOS self-tests where the same thing is meant (`dialogs`, `popout`, `tray`) and
//! `window`, which holds the first window for a look from outside (`TRIAL_GO` names a file whose appearance ends the wait).
//!
//! A test ends with the program's ordinary quit; the exit code is 0 only when that quit ends the program by itself.

pub mod host;

use futures::channel::mpsc::UnboundedSender;
use gpui::{AnyWindowHandle, App, AsyncApp, Keystroke, Window};
use gpui_trial::commands::{ABOUT, CLOSE, Command};
use gpui_trial::dialogs::blocking;
use gpui_trial::shell::{Shell, run as command};
use gpui_trial::system::adapter;
use gpui_trial::tray::{NativeTray, TrayEvent};
use paddock_menu::model::QUIT_COMMAND;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A step that shows nothing new for this long is stuck (`TRIAL_STUCK_SECONDS` shortens it for the planted faults). Steps take well
/// under a second, and the processor draws here.
fn stuck() -> Duration {
    Duration::from_secs(std::env::var("TRIAL_STUCK_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(20))
}

/// `TRIAL_PLANT=<test>` plants one fault in that test, to show that the test goes red: the dialog is sent a key it ignores, the view is
/// never docked again, the tray has no host on the bus.
fn planted(test: &str) -> bool {
    std::env::var("TRIAL_PLANT").is_ok_and(|v| v == test)
}

type Outcome = Result<String, String>;

/// Before the program starts: the tray test needs its host on the bus first, as a desktop has it.
pub fn prepare(name: &str) -> Result<Option<host::Host>, String> {
    if name == "tray" && !planted("tray") { host::Host::start().map(Some) } else { Ok(None) }
}

pub fn run(name: String, host: Option<host::Host>, _tray: Rc<NativeTray>, _events: UnboundedSender<TrayEvent>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut t = Test { cx: cx.clone() };
        let result = match name.as_str() {
            "window" => t.window().await,
            "dialogs" => t.dialogs().await,
            "popout" => t.pop_out().await,
            "tray" => match host {
                Some(host) => t.tray(host).await,
                None => Err("the tray host was not started".into()),
            },
            other => Err(format!("no self-test {other}")),
        };
        match result {
            Ok(m) => {
                // The tray test ends by its own Quit item, which may end the program before this line.
                if name != "tray" {
                    println!("PASS {name}: {m}");
                    // The ordinary quit; the program must end by itself.
                    t.cx.update(|cx| command(&Command::new(QUIT_COMMAND), cx));
                }
                t.cx.background_executor().timer(Duration::from_secs(15)).await;
                println!("FAIL {name}: the program did not end 15 s after its quit");
                std::process::exit(3);
            }
            Err(m) => {
                println!("FAIL {name}: {m}");
                std::process::exit(1);
            }
        }
    })
    .detach();
}

struct Test {
    cx: AsyncApp,
}

impl Test {
    async fn until(&mut self, what: &str, mut ready: impl FnMut(&mut App) -> bool) -> Result<(), String> {
        let start = Instant::now();
        while !self.cx.update(&mut ready) {
            if start.elapsed() > stuck() {
                return Err(format!("stuck: {what}"));
            }
            self.cx.background_executor().timer(Duration::from_millis(5)).await;
        }
        Ok(())
    }

    async fn pause(&mut self, ms: u64) {
        self.cx.background_executor().timer(Duration::from_millis(ms)).await;
    }

    fn main(&mut self) -> Option<AnyWindowHandle> {
        self.cx.update(|cx| cx.global::<Shell>().main().map(|(w, _)| *w))
    }

    async fn main_open(&mut self) -> Result<AnyWindowHandle, String> {
        self.until("the main window opens", |cx| {
            cx.global::<Shell>().main().is_some() && cx.windows().len() == 1
        })
        .await?;
        self.main().ok_or_else(|| "no main window".into())
    }

    /// The adapter that draws the window, and a few frames that really came.
    async fn window(&mut self) -> Outcome {
        let main = self.main_open().await?;
        let adapter = self
            .cx
            .update(|cx| main.update(cx, |_, w: &mut Window, _| adapter(w)))
            .map_err(|e| e.to_string())?;
        println!("ADAPTER {adapter:?}");
        let frames = std::rc::Rc::new(std::cell::Cell::new(0u32));
        fn next(frames: std::rc::Rc<std::cell::Cell<u32>>, w: &mut Window) {
            frames.set(frames.get() + 1);
            w.on_next_frame(move |w, _| next(frames, w));
            w.refresh();
        }
        let f = frames.clone();
        self.cx
            .update(|cx| main.update(cx, |_, w: &mut Window, _| next(f, w)))
            .map_err(|e| e.to_string())?;
        let f = frames.clone();
        self.until("30 frames are drawn", move |_| f.get() >= 30).await?;
        // The window is on the screen and drawn: a look from outside (a picture of the server's screen) takes place now.
        println!("READY window: {} frames", frames.get());
        if let Some(go) = std::env::var_os("TRIAL_GO") {
            let go = std::path::PathBuf::from(go);
            self.until("the look from outside is done", move |_| go.exists()).await?;
        }
        Ok(format!("main window drawn by {} ({} frames)", adapter.name, frames.get()))
    }

    async fn dialogs(&mut self) -> Outcome {
        let main = self.main_open().await?;
        for round in 1..=6 {
            self.cx.update(|cx| command(&Command::new(ABOUT), cx));
            self.until("the dialog opens", move |cx| {
                blocking(main.window_id(), cx).is_some() && cx.windows().len() == 2
            })
            .await?;
            self.pause(150).await;
            let dialog = self.cx.update(|cx| blocking(main.window_id(), cx)).ok_or("no dialog")?;
            let key = Keystroke::parse(if planted("dialogs") {
                "a"
            } else if round % 2 == 0 {
                "enter"
            } else {
                "escape"
            }).map_err(|e| e.to_string())?;
            let sent = self.cx.update(|cx| dialog.update(cx, |_, w, cx| w.dispatch_keystroke(key, cx)));
            sent.map_err(|e| e.to_string())?;
            self.until("the dialog closes", |cx| cx.windows().len() == 1).await?;
        }
        Ok("6 rounds: the dialog opens over the main window, Escape and Enter close it, the main window stays".into())
    }

    async fn pop_out(&mut self) -> Outcome {
        self.main_open().await?;
        let bench = self
            .cx
            .update(|cx| cx.global::<Shell>().main().map(|(_, b)| b.clone()))
            .ok_or("no workbench")?;
        for round in 1..=10 {
            self.cx.update(|cx| command(&Command::new("view.pop-out:live"), cx));
            let b = bench.clone();
            self.until("the live view pops out", move |cx| {
                b.read(cx).window_of("live", cx).is_some() && cx.windows().len() == 2
            })
            .await?;
            self.pause(120).await;
            if !planted("popout") {
                self.cx.update(|cx| command(&Command::new("view.dock:live"), cx));
            }
            let b = bench.clone();
            self.until("the live view is docked", move |cx| {
                b.read(cx).where_is("live", cx) == "dock" && cx.windows().len() == 1
            })
            .await
            .map_err(|e| format!("round {round}: {e}"))?;
        }
        Ok("10 rounds out and back".into())
    }

    /// The tray as a panel sees it: the item registers, its menu is there, a click on `Show` brings the closed window back, `Quit` ends us.
    async fn tray(&mut self, host: host::Host) -> Outcome {
        let main = self.main_open().await?;
        let host = Arc::new(host);
        // The calls below block on the bus: they run on a thread of their own, and this task waits for their answer.
        let item = {
            let h = host.clone();
            self.off_thread(move || h.item(Duration::from_secs(15))).await?
        };
        let (id, title) = {
            let (h, i) = (host.clone(), item.clone());
            self.off_thread(move || h.identity(&i)).await?
        };
        let menu = {
            let (h, i) = (host.clone(), item.clone());
            self.off_thread(move || h.menu(&i)).await?
        };
        let labels: Vec<String> = menu.iter().map(|e| e.label.clone()).collect();
        println!("TRAY item {item}, id {id}, title {title:?}, menu {labels:?}");
        let find = |text: &str| menu.iter().find(|e| e.label == text && e.enabled).map(|e| e.id).ok_or(format!("no enabled item {text:?} in {labels:?}"));
        let (show, quit) = (find("Show Paddock trial")?, find("Quit")?);
        // Close the window the way a person does (the Close command, which asks the app's own close rule): the app stays in the tray.
        // Removing the window directly would leave the app believing it still has one, and Show would find nothing to do (run 11759).
        self.cx.update(|cx| main.update(cx, |_, _, cx| command(&Command::new(CLOSE), cx))).map_err(|e| e.to_string())?;
        self.until("the window closes", |cx| cx.windows().is_empty()).await?;
        {
            let (h, i) = (host.clone(), item.clone());
            self.off_thread(move || h.click(&i, show)).await?;
        }
        self.until("Show brings the window back", |cx| cx.windows().len() == 1).await?;
        println!("READY tray");
        println!("PASS tray: item registered as {title:?}, menu {labels:?}, Show brought the window back, Quit follows");
        let (h, i) = (host.clone(), item.clone());
        self.off_thread(move || h.click(&i, quit)).await?;
        // The item's Quit ends the program by itself; the caller fails the test when it is still here after 15 s.
        Ok(String::new())
    }

    async fn off_thread<T: Send + 'static>(&mut self, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.await.map_err(|_| "the helper thread ended without an answer".to_string())?
    }
}
