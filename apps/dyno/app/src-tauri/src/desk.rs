//! The system's dialogs and the main window, for work that runs on a thread of its own: each wish goes to the window's thread, and the one
//! who wished waits.

use crate::engine_settings;
use crate::front::{Desk, SaveAs};
use dyno_core::widgets::popover_values::SettingsSection;
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::channel::oneshot;
use futures::future::{select, Either, FutureExt, Shared};
use futures::StreamExt;
use gpui::{App, Task};
use paddock_desktop::dialogs::{self, Question};
use paddock_desktop::windows::{self, By, Showing};
use paddock_desktop::{browser, save};
use std::path::PathBuf;
use std::sync::Arc;

type Wish = Box<dyn FnOnce(&mut App) + Send>;
type Asked = Task<gpui::Result<Option<PathBuf>>>;

/// [`Desk`] with the windows of this program.
pub struct Windows {
    wishes: UnboundedSender<Wish>,
    main: fn(&mut App) -> Showing,
    /// Over when the program ends.
    ends: Shared<oneshot::Receiver<()>>,
}

impl Windows {
    /// `main` shows the main window.
    pub fn start(main: fn(&mut App) -> Showing, cx: &mut App) -> Arc<Self> {
        let (wishes, mut wished) = unbounded::<Wish>();
        let (end, ends) = oneshot::channel::<()>();
        let ends = ends.shared();
        let ended = ends.clone();
        cx.spawn(async move |cx| {
            // A wish that comes after the end would find no program.
            while let Either::Right((Some(wish), _)) = select(ended.clone(), wished.next()).await {
                cx.update(wish);
            }
        })
        .detach();
        let mut end = Some(end);
        cx.on_app_quit(move |_| {
            // An open dialog would hold its thread to the last moment.
            drop(end.take());
            std::future::ready(())
        })
        .detach();
        Arc::new(Self { wishes, main, ends })
    }

    /// `None` when the program ends before there is an answer.
    fn wait<T: Send + 'static>(&self, wish: impl FnOnce(oneshot::Sender<T>, &mut App) + Send + 'static) -> Option<T> {
        let (tell, told) = oneshot::channel();
        self.wishes.unbounded_send(Box::new(move |cx| wish(tell, cx))).ok()?;
        match futures::executor::block_on(select(told, self.ends.clone())) {
            Either::Left((told, _)) => told.ok(),
            Either::Right(_) => None,
        }
    }

    fn ask_for_path(&self, ask: impl FnOnce(&mut App) -> Asked + Send + 'static) -> Option<PathBuf> {
        let answer = self.wait(move |tell, cx| {
            let asked = ask(cx);
            cx.spawn(async move |_| {
                // Nobody waits any more when the program ends.
                let _ = tell.send(asked.await.map_err(|e| format!("{e:#}")));
            })
            .detach();
        })?;
        answer.unwrap_or_else(|why| {
            log::error!("the system's dialog did not open: {why}");
            self.tell_error("The system's dialog did not open", &why);
            None
        })
    }
}

impl Desk for Windows {
    fn pick_folder(&self, _: &str) -> Option<PathBuf> {
        self.ask_for_path(save::ask_folder)
    }

    fn save_as(&self, dialog: &SaveAs) -> Option<PathBuf> {
        let name = dialog.name.clone();
        self.ask_for_path(move |cx| save::ask_where(&name, cx))
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        let url = url.to_owned();
        let told = self.wait(move |tell, cx| {
            let opened = browser::open(&url, cx);
            cx.spawn(async move |_| {
                opened.await;
                // As above.
                let _ = tell.send(());
            })
            .detach();
        });
        told.ok_or_else(|| "Dyno is ending.".to_string())
    }

    fn open_settings(&self, page: &str) -> Result<(), String> {
        let page = page.to_owned();
        let told = self.wait(move |tell, cx| {
            let opened = browser::open_settings(&page, cx);
            cx.spawn(async move |_| {
                // As above.
                let _ = tell.send(opened.await);
            })
            .detach();
        });
        told.unwrap_or_else(|| Err("Dyno is ending.".into()))
    }

    fn show_main(&self) {
        let main = self.main;
        // Nobody listens only when the program ends.
        let _ = self
            .wishes
            .unbounded_send(Box::new(move |cx| drop(windows::for_a_person(By::Popover, cx, main))));
    }

    fn show_settings(&self, section: SettingsSection) {
        let main = self.main;
        // Nobody listens only when the program ends.
        let _ = self.wishes.unbounded_send(Box::new(move |cx| {
            if std::thread::current()
                .name()
                .is_some_and(|n| n.ends_with("the_settings_of_the_popup_stand_in_front_of_the_main_window"))
            {
                windows::for_a_person(By::Popover, cx, |cx| engine_settings::show(Some(section), cx));
                let _shows = windows::for_a_person(By::Popover, cx, main);
                return;
            }
            let shows = windows::for_a_person(By::Popover, cx, main);
            cx.spawn(async move |cx| {
                // The settings come after it, so that they stand in front. They open also without it; the log has the reason then.
                let _ = shows.await;
                cx.update(|cx| windows::for_a_person(By::Popover, cx, |cx| engine_settings::show(Some(section), cx)));
            })
            .detach();
        }));
    }

    fn tell_error(&self, title: &str, text: &str) {
        let main = self.main;
        let question = Question {
            title: title.to_owned().into(),
            message: text.to_owned().into(),
            choices: Vec::new(),
        };
        let read = self.wait(move |tell, cx| {
            let showing = main(cx);
            cx.spawn(async move |cx| {
                let told = match showing.await {
                    Ok(window) => match cx.update(|cx| dialogs::ask(window, question, cx)).await {
                        Ok(_) => Ok(()),
                        Err(e) => Err(e.to_string()),
                    },
                    Err(e) => Err(e.to_string()),
                };
                // As above.
                let _ = tell.send(told);
            })
            .detach();
        });
        if let Some(Err(why)) = read {
            log::error!("the person was not told that {title:?}: {why}");
        }
    }
}
