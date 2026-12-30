#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Starts Paddock Sample.

extern crate paddock_kit as gpui;

use gpui::App;

fn start(cx: &mut App) {
    match paddock_sample::start(cx) {
        Ok(showing) => cx
            .spawn(async move |cx| {
                if let Err(e) = showing.await {
                    cx.update(|cx| end(&e.into(), cx));
                }
            })
            .detach(),
        Err(e) => end(&e, cx),
    }
}

fn end(why: &anyhow::Error, cx: &mut App) {
    eprintln!("{}: {why:#}", paddock_sample::NAME);
    cx.quit();
}

#[expect(clippy::disallowed_methods, reason = "this is the program")]
fn main() {
    gpui::application().with_assets(gpui::assets::Assets).run(start);
}
