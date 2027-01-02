//! What the sample can do from its menus and with keys.

use crate::{NAME, SPEC, workbench};
use gpui::theme::{Density, Look, Scheme, Theme};
use gpui::{App, Result};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::{about, report, safe_mode, settings, updates, windows};

/// Sets the menus, and again whenever the look changes: they show how it stands. The one for the panels comes when there are some.
pub fn start(cx: &mut App) -> Result<()> {
    set(cx)?;
    let again = |cx: &mut App| {
        if let Err(e) = set(cx) {
            log::error!("the menus stay as they were: {e:#}");
        }
    };
    cx.observe_global::<Theme>(again).detach();
    workbench::on_open(again, cx);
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
    let mut own = vec![Entry::from(about)];
    // Nobody publishes the sample, so it has no release's page. A program with updates gets this command.
    own.extend(about::news(&SPEC).map(Entry::from));
    own.extend([
        updates::command().into(),
        Entry::Separator,
        settings.into(),
        report::command().into(),
        safe_mode::command(cx).into(),
        Entry::Separator,
        quit.into(),
    ]);
    let mut menus = vec![
        Menu::new("app", "Sample", own),
        Menu::new("file", "File", [Entry::from(close.keys("Mod+W"))]),
        Menu::new("view", "View", view),
    ];
    let panels = workbench::commands(cx);
    if !panels.is_empty() {
        menus.push(Menu::new("window", "Window", panels));
    }
    Ok(menus::set(NAME, menus, cx)?)
}

fn look(then: Look) -> impl Fn(&mut App) + 'static {
    move |cx| settings::change_look(then, cx)
}
