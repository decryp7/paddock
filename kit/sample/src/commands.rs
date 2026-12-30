//! What the sample can do from its menus and with keys.

use crate::NAME;
use gpui::theme::{Density, Look, Scheme, Theme};
use gpui::{App, Result};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::{about, report, safe_mode, settings, updates, windows};

/// Sets the menus, and again whenever the look changes: they show how it stands.
pub fn start(cx: &mut App) -> Result<()> {
    set(cx)?;
    cx.observe_global::<Theme>(|cx| {
        if let Err(e) = set(cx) {
            log::error!("the menus stay as they were: {e:#}");
        }
    })
    .detach();
    Ok(())
}

fn set(cx: &mut App) -> Result<()> {
    let now = Theme::get(cx).look;
    let other = match now.scheme {
        Scheme::Dark => Scheme::Light,
        Scheme::Light => Scheme::Dark,
    };
    let dark = Command::new("view.dark", "Dark theme", look(Look { scheme: other, ..now })).keys("Mod+Shift+D");
    let density = |id, label, density| {
        let then = Look { density, ..now };
        Entry::from(Command::new(id, label, look(then)).checked(now == then))
    };
    let densities = vec![
        density("view.comfortable", "Comfortable", Density::Comfortable),
        density("view.standard", "Standard", Density::Standard),
        density("view.compact", "Compact", Density::Compact),
    ];
    let quit = Command::quit(format!("Quit {NAME}"), windows::quit);
    let settings = Command::new("settings", "Settings...", |cx| drop(settings::show(cx))).keys("Mod+,");
    let about = Command::new("about", format!("About {NAME}"), |cx| drop(about::show(cx)));
    let news = Command::new("news", "What's new", |cx| drop(about::show_news(cx)));
    let close = Command::new("window.close", "Close window", |cx| {
        if let Some(window) = cx.active_window() {
            windows::ask_to_close(window, cx);
        }
    });
    let pages = Command::new("view.pages", "Window with pages", crate::pages::show);
    let [all, go] = paddock_desktop::palette::commands();
    let view = [
        all.into(),
        go.into(),
        pages.into(),
        Entry::Separator,
        dark.checked(now.scheme == Scheme::Dark).into(),
        Entry::Separator,
        Entry::Submenu("Density".into(), densities),
    ];
    let menus = vec![
        Menu::new(
            "app",
            "Sample",
            [
                Entry::from(about),
                news.into(),
                updates::command().into(),
                Entry::Separator,
                settings.into(),
                report::command().into(),
                safe_mode::command(cx).into(),
                Entry::Separator,
                quit.into(),
            ],
        ),
        Menu::new("file", "File", [Entry::from(close.keys("Mod+W"))]),
        Menu::new("view", "View", view),
    ];
    Ok(menus::set(NAME, menus, cx)?)
}

fn look(then: Look) -> impl Fn(&mut App) + 'static {
    move |cx| settings::change_look(then, cx)
}
