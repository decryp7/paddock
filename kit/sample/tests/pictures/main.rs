//! Pictures of the sample's pages, compared with the stored ones. `UPDATE_PICTURES=1` stores new ones; a person looks at them then.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

mod health;
mod state;

use gpui::test_support::image::RgbaImage;
use gpui::test_support::pictures::{Meant, NotMeasured, Studio, compare, difference, run, storing};
use gpui::theme::{Accent, Contrast, Density, Look, Scheme, Shade, Theme};
use gpui::{
    AnyWindowHandle, AppContext, Context, IntoElement, Modifiers, MouseButton, ParentElement, Render, Styled, Window, div, px, size,
};
use jiff::tz::TimeZone;
use paddock_desktop::dialogs::{Choice, Question, ask, blocking};
use paddock_desktop::dock::{self, Dock};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::notices::{self, FakeClock, FakeToaster, List, NoticeId, Program};
use paddock_desktop::system::{self, Seen};
use paddock_desktop::tray::{self, Event, Memory, Place, Rect};
use paddock_desktop::{crash, layout, login, removal, report, settings, updates, windows};
use paddock_health::notify::os::Target;
use paddock_sample::{Charts, Editor, Main, Page, Tables, Workbench, workbench};
use serde_json::json;
use std::cell::OnceCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

mod board;

fn main() {
    run(
        env!("CARGO_PKG_NAME"),
        &[
            ("the_first_page_looks_as_stored", the_first_page_looks_as_stored),
            ("a_test_that_ends_early_closes_its_dialog", a_test_that_ends_early_closes_its_dialog),
            (
                "the_main_window_and_its_dialogs_look_as_stored",
                the_main_window_and_its_dialogs_look_as_stored,
            ),
            ("the_menu_bar_in_a_window_looks_as_stored", the_menu_bar_in_a_window_looks_as_stored),
            ("the_tables_look_as_stored", the_tables_look_as_stored),
            ("a_menu_of_a_table_looks_as_stored", a_menu_of_a_table_looks_as_stored),
            ("the_workbench_looks_as_stored", the_workbench_looks_as_stored),
            (
                "the_lists_of_panels_and_a_window_with_two_groups_look_as_stored",
                the_lists_of_panels_and_a_window_with_two_groups_look_as_stored,
            ),
            ("the_editor_looks_as_stored", the_editor_looks_as_stored),
            ("the_popover_looks_as_stored", the_popover_looks_as_stored),
            ("the_report_of_a_problem_looks_as_stored", the_report_of_a_problem_looks_as_stored),
            ("the_window_with_pages_looks_as_stored", the_window_with_pages_looks_as_stored),
            ("the_settings_look_as_stored", the_settings_look_as_stored),
            ("the_pages_of_the_settings_look_as_stored", the_pages_of_the_settings_look_as_stored),
            (
                "the_question_after_a_crash_looks_as_stored",
                the_question_after_a_crash_looks_as_stored,
            ),
            (
                "the_question_when_the_disk_does_not_answer_looks_as_stored",
                the_question_when_the_disk_does_not_answer_looks_as_stored,
            ),
            ("about_looks_as_stored", about_looks_as_stored),
            ("the_messages_look_as_stored", the_messages_look_as_stored),
            ("the_past_messages_look_as_stored", the_past_messages_look_as_stored),
            (
                "the_past_messages_in_groups_look_as_stored",
                the_past_messages_in_groups_look_as_stored,
            ),
            (
                "the_question_of_the_last_window_looks_as_stored",
                the_question_of_the_last_window_looks_as_stored,
            ),
            ("the_charts_look_as_stored", the_charts_look_as_stored),
            ("the_board_looks_as_stored", board::the_board_looks_as_stored),
            ("the_states_look_as_stored", state::the_states_look_as_stored),
            ("health_and_jobs_look_as_stored", health::health_and_jobs_look_as_stored),
            ("a_picture_of_another_page_is_refused", a_picture_of_another_page_is_refused),
            ("a_planted_colour_turns_the_picture_red", a_planted_colour_turns_the_picture_red),
        ],
    );
}

fn first_page(look: Look) -> Result<RgbaImage, NotMeasured> {
    Studio::new(look, gpui::assets::Assets).shoot(1200.0, 940.0, |window, cx| cx.new(|cx| Page::new(window, cx)))
}

fn the_first_page_looks_as_stored() -> Result<(), NotMeasured> {
    let look = Look::new(Accent::GRAPHITE);
    let more = Look {
        contrast: Contrast::More,
        ..look
    };
    let looks = [
        ("first-page-dark", look),
        (
            "first-page-light",
            Look {
                scheme: Scheme::Light,
                ..look
            },
        ),
        (
            "first-page-dark-compact",
            Look {
                density: Density::Compact,
                ..look
            },
        ),
        ("first-page-contrast", more),
        (
            "first-page-contrast-light",
            Look {
                scheme: Scheme::Light,
                ..more
            },
        ),
    ];
    for (name, look) in looks {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let window = studio.open(1200.0, 940.0, |window, cx| cx.new(|cx| Page::new(window, cx)));
        is_as_stored(&mut studio, window, name, Meant::Part("colours"))?;
    }
    Ok(())
}

/// Draws the window and compares it with the stored picture, or stores it. A window with pages names the page that is `meant`.
fn is_as_stored(studio: &mut Studio, window: AnyWindowHandle, name: &str, meant: Meant) -> Result<(), NotMeasured> {
    studio.is_meant(window, meant);
    let now = studio.picture(window)?;
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures");
    compare(&folder, Path::new(env!("CARGO_TARGET_TMPDIR")), name, &now, storing()).check(name)
}

fn the_main_window_and_its_dialogs_look_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    main_and_dialogs("", dark)?;
    main_and_dialogs(
        "-light",
        Look {
            scheme: Scheme::Light,
            ..dark
        },
    )
}

/// The menu bar as Windows and Linux have it in the title bar.
struct Bar;

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let bar = div().h(t.layout.title_bar_height).w_full().bg(t.colors.surface_1);
        div().size_full().bg(t.colors.bg).child(bar.children(menus::bar(window, cx)))
    }
}

fn the_menu_bar_in_a_window_looks_as_stored() -> Result<(), NotMeasured> {
    let mut studio = Studio::new(Look::new(Accent::GRAPHITE), gpui::assets::Assets);
    let command = |label: &str| Command::new(label.replace(' ', "-"), label, |_| {});
    let view = [
        command("Dark theme").keys("Mod+Shift+D").checked(true).into(),
        command("Show hidden files").checked(false).into(),
        Entry::Separator,
        command("Reload").keys("F5").off(true).into(),
        Entry::Submenu("Density".into(), vec![command("Compact").into()]),
    ];
    let menus = vec![
        Menu::new("view", "View", view),
        Menu::new("help", "Help", [command("About").into()]),
    ];
    studio.update(|cx| menus::set("Sample", menus, cx)).unwrap();
    let window = studio.open(480.0, 260.0, |_, cx| cx.new(|_| Bar));
    studio.picture(window)?;
    studio.click(window, "View");
    is_as_stored(&mut studio, window, "menu", Meant::Part("menu-0"))
}

/// The four looks, and how a picture of each is called.
fn looks() -> [(&'static str, Look); 4] {
    let dark = Look::new(Accent::GRAPHITE);
    let of = |scheme, contrast| Look { scheme, contrast, ..dark };
    [
        ("", dark),
        ("-light", of(Scheme::Light, Contrast::Standard)),
        ("-contrast", of(Scheme::Dark, Contrast::More)),
        ("-contrast-light", of(Scheme::Light, Contrast::More)),
    ]
}

/// The menu of the columns, with ticks.
fn a_menu_of_a_table_looks_as_stored() -> Result<(), NotMeasured> {
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let window = studio.open(1000.0, 420.0, |_, cx| cx.new(Tables::new));
        studio.picture(window)?;
        studio.click_with(MouseButton::Right, window, "title-size");
        studio.press(window, "down");
        is_as_stored(&mut studio, window, &format!("table-menu{end}"), Meant::Part("menu-0"))?;
    }
    Ok(())
}

fn the_tables_look_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    for (end, look) in [("", dark), ("-light", light)] {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let events = Rc::new(OnceCell::new());
        let shown = events.clone();
        let window = studio.open(1000.0, 720.0, move |_, cx| {
            let tables = cx.new(Tables::new);
            let _ = shown.set(tables.read(cx).events().downgrade());
            tables
        });
        studio.picture(window)?;
        // Row 25,000,006 of the log.
        studio.update(|cx| {
            let events = events.get().unwrap().upgrade().unwrap();
            events.update(cx, |t, cx| t.select(Some(25_000_005), cx));
        });
        is_as_stored(&mut studio, window, &format!("tables{end}"), Meant::Part("table-columns"))?;
    }
    Ok(())
}

/// A file with an error and a warning, and a line with an error.
fn the_editor_looks_as_stored() -> Result<(), NotMeasured> {
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let window = studio.open(800.0, 480.0, |window, cx| cx.new(|cx| Editor::new(window, cx)));
        studio.picture(window)?;
        // In the field of the line, above the button.
        studio.click(window, "new-setting-text");
        studio.press(window, "c o l o r space = space 7");
        is_as_stored(&mut studio, window, &format!("editor{end}"), Meant::Part("new-setting-wrong"))?;
    }
    Ok(())
}

/// As it starts, with a panel over the others and one at the side, and the window of one.
fn the_workbench_looks_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    let more = Look {
        contrast: Contrast::More,
        ..dark
    };
    for (end, look) in [("", dark), ("-light", light), ("-contrast", more)] {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        studio.update(workbench::start);
        let dock = Rc::new(OnceCell::new());
        let made = dock.clone();
        let window = studio.open(1000.0, 640.0, move |window, cx| {
            let page = cx.new(|cx| Workbench::new(window, cx));
            let _ = made.set(page.read(cx).dock().downgrade());
            page
        });
        is_as_stored(&mut studio, window, &format!("workbench{end}"), Meant::Part("reset-panels"))?;
        // The tool of the left part over the documents, and then on a guide with the shade of its new place.
        studio.holds(window, "title-sample.files");
        studio.drags_to(window, "panel-sample.notes");
        studio.drags_to(window, "guide-right");
        is_as_stored(&mut studio, window, &format!("workbench-drag{end}"), Meant::Part("shade"))?;
        studio.press(window, "escape");
        studio.lets_go(window, "panel-sample.notes");
        let mut act = |f: &dyn Fn(&mut Dock, &mut Window, &mut Context<Dock>)| {
            let dock = dock.get().unwrap();
            studio.update(|cx| {
                window
                    .update(cx, |_, window, cx| dock.update(cx, |dock, cx| f(dock, window, cx)))
                    .unwrap()
                    .unwrap()
            });
            studio.update(|_| {});
        };
        act(&|dock, window, cx| dock.put("sample.log", dock::Place::Hidden, window, cx));
        act(&|dock, window, cx| dock.show("sample.hints", window, cx));
        is_as_stored(
            &mut studio,
            window,
            &format!("workbench-moved{end}"),
            Meant::Part("title-sample.hints"),
        )?;
        let out = studio.update(|cx| {
            let dock = dock.get().unwrap().upgrade().unwrap();
            window
                .update(cx, |_, window, cx| {
                    dock.update(cx, |dock, cx| dock.put("sample.files", dock::Place::PoppedOut, window, cx))
                })
                .unwrap();
            dock
        });
        let own = studio.update(|cx| out.read(cx).window("sample.files", cx)).unwrap();
        studio.update(|_| drop(out));
        is_as_stored(&mut studio, own, &format!("panel-window{end}"), Meant::Part("panel-sample.files"))?;
    }
    Ok(())
}

/// What Ctrl+Tab shows, and two tools beside each other in a window that was pulled out.
fn the_lists_of_panels_and_a_window_with_two_groups_look_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    let more = Look {
        contrast: Contrast::More,
        ..dark
    };
    for (end, look) in [("", dark), ("-light", light), ("-contrast", more)] {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        studio.update(workbench::start);
        let dock = Rc::new(OnceCell::new());
        let made = dock.clone();
        let window = studio.open(1000.0, 640.0, move |window, cx| {
            let page = cx.new(|cx| Workbench::new(window, cx));
            assert!(made.set(page.read(cx).dock().downgrade()).is_ok());
            page
        });
        let held = Modifiers::control();
        studio.keeps_down(window, held);
        studio.press(window, "ctrl-tab");
        is_as_stored(&mut studio, window, &format!("panel-lists{end}"), Meant::Part("dock-switcher"))?;
        studio.press(window, "ctrl-escape");
        studio.keeps_down(window, Modifiers::default());
        // The title takes both tabs along, and beside the guides they get a window together.
        studio.holds(window, "title-sample.log");
        studio.drags_to(window, "panel-sample.notes");
        studio.drags_to(window, "reset-panels");
        studio.lets_go(window, "reset-panels");
        let own = studio.update(|cx| dock.get().unwrap().upgrade().unwrap().read(cx).window("sample.log", cx));
        let own = own.expect("they have a window");
        studio.holds(own, "tab-sample.problems");
        studio.drags_to(own, "panel-sample.log");
        studio.drags_to(own, "guide-right");
        studio.lets_go(own, "guide-right");
        is_as_stored(
            &mut studio,
            own,
            &format!("panel-window-two{end}"),
            Meant::Part("title-sample.problems"),
        )?;
    }
    Ok(())
}

/// With a value that is refused, one that needs a new start, and one that is back at its default.
fn the_settings_look_as_stored() -> Result<(), NotMeasured> {
    for (end, theme, contrast) in [
        ("", "dark", "standard"),
        ("-light", "light", "standard"),
        ("-contrast", "dark", "more"),
        ("-contrast-light", "light", "more"),
    ] {
        let mut studio = Studio::new(Look::new(Accent::GRAPHITE), gpui::assets::Assets);
        studio.update(paddock_sample::settings::start).unwrap();
        let entry = login::Memory::default();
        entry.now().made = login::State::Waits;
        studio.update(|cx| login::start(paddock_sample::NAME, entry, cx));
        studio.update(|cx| removal::start(paddock_sample::NAME, Vec::new(), cx));
        studio.update(|cx| {
            drop(settings::change(
                "pd.appearance",
                json!({ "theme": theme, "contrast": contrast }),
                cx,
            ))
        });
        studio.update(|cx| drop(settings::change("measuring", json!({ "readers": 8, "disks": true }), cx)));
        studio.update(|cx| drop(settings::show(cx)));
        let window = studio.update(|cx| windows::get("settings", cx)).unwrap();
        studio.picture(window)?;
        // "Measuring", then "Warn above".
        studio.click(window, "Measuring");
        studio.picture(window)?;
        studio.click(window, "measuring.limit");
        studio.press(window, "secondary-a 5 enter");
        studio.expects(window, "measuring.limit-wrong");
        is_as_stored(&mut studio, window, &format!("settings{end}"), Meant::Page("measuring"))?;
        studio.update(|cx| windows::close("settings", cx));
    }
    Ok(())
}

/// The pages of the settings that are more than fields.
fn the_pages_of_the_settings_look_as_stored() -> Result<(), NotMeasured> {
    for (end, theme) in [("", "dark"), ("-light", "light")] {
        let mut studio = Studio::new(Look::new(Accent::GRAPHITE), gpui::assets::Assets);
        studio.update(paddock_sample::settings::start).unwrap();
        let entry = login::Memory::default();
        entry.now().made = login::State::Waits;
        studio.update(|cx| login::start(paddock_sample::NAME, entry, cx));
        studio.update(paddock_sample::about::start).unwrap();
        studio.update(|cx| drop(settings::change("pd.appearance", json!({ "theme": theme }), cx)));
        for (name, section, shows) in [
            ("login", login::SECTION, "login-switch"),
            ("updates", updates::SECTION, "updates-download"),
        ] {
            let info = updates::Info {
                version: "1.4.0".into(),
                current_version: paddock_sample::SPEC.version.into(),
                notes: "- The list of messages opens at once.\n- A second Quit joins the first.".into(),
                pub_date: None,
                size: None,
            };
            studio.update(|cx| updates::pretend(updates::Phase::Available { info }, cx));
            studio.update(|cx| drop(settings::show_at(section, cx)));
            let window = studio.update(|cx| windows::get("settings", cx)).unwrap();
            studio.expects(window, shows);
            is_as_stored(&mut studio, window, &format!("settings-{name}{end}"), Meant::Page(section))?;
        }
        let install = updates::Failed::Install { version: "1.4.0".into() };
        let declined = updates::Error::Refused {
            refusal: updates::refusal::Refusal::Declined,
            way: updates::packaging::Packaging::Deb,
            detail: String::new(),
        };
        for (name, work, error, shows) in [
            ("install", install, declined, "updates-again"),
            ("check", updates::Failed::Check, updates::Error::Offline, "updates-again"),
        ] {
            let failed = updates::Phase::Failed { work, error, info: None };
            studio.update(|cx| updates::pretend(failed, cx));
            let window = studio.update(|cx| windows::get("settings", cx)).unwrap();
            studio.expects(window, shows);
            is_as_stored(
                &mut studio,
                window,
                &format!("settings-{name}-failed{end}"),
                Meant::Page(updates::SECTION),
            )?;
        }
        studio.update(|cx| windows::close("settings", cx));
    }
    Ok(())
}

fn the_question_after_a_crash_looks_as_stored() -> Result<(), NotMeasured> {
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let seen = Seen {
            scheme: look.scheme,
            contrast: look.contrast,
        };
        studio
            .update(|cx| {
                let system = system::pretended(seen, cx);
                crash::show(&paddock_sample::SPEC, system, cx)
            })
            .unwrap();
        let window = studio.update(|cx| windows::get(crash::NAME, cx)).unwrap();
        is_as_stored(&mut studio, window, &format!("after-crash{end}"), Meant::Part("safe"))?;
    }
    Ok(())
}

/// The program shall end, and what changed can't be stored.
fn the_question_when_the_disk_does_not_answer_looks_as_stored() -> Result<(), NotMeasured> {
    for (end, scheme) in [("", Scheme::Dark), ("-light", Scheme::Light)] {
        let look = Look {
            scheme,
            ..Look::new(Accent::GRAPHITE)
        };
        let mut studio = Studio::new(look, gpui::assets::Assets);
        studio.update(|cx| layout::start_with(None, cx));
        let main = studio.open(1000.0, 640.0, |window, cx| cx.new(|cx| Page::new(window, cx)));
        studio.update(|cx| {
            windows::pretend_stuck("layout", cx);
            windows::end(cx, |_| {});
        });
        let clock = studio.update(|cx| cx.background_executor().clone());
        clock.advance_clock(Duration::from_secs(10));
        clock.run_until_parked();
        let question = studio.update(|cx| blocking(main.window_id(), cx)).expect("the end asks");
        is_as_stored(
            &mut studio,
            question,
            &format!("quit-unsaved{end}"),
            Meant::Part("Quit without saving"),
        )?;
    }
    Ok(())
}

/// With the licence of a font open.
fn about_looks_as_stored() -> Result<(), NotMeasured> {
    for (end, scheme) in [("", Scheme::Dark), ("-light", Scheme::Light)] {
        let look = Look {
            scheme,
            ..Look::new(Accent::GRAPHITE)
        };
        let mut studio = Studio::new(look, gpui::assets::Assets);
        studio.update(paddock_sample::about::start).unwrap();
        studio.update(|cx| drop(paddock_desktop::about::show(cx)));
        let window = studio.update(|cx| windows::get("about", cx)).unwrap();
        studio.picture(window)?;
        // "IBM Plex Sans".
        studio.click(window, "IBM Plex Sans");
        is_as_stored(&mut studio, window, &format!("about{end}"), Meant::Part("copy-facts"))?;
        studio.update(|cx| windows::close("about", cx));
    }
    Ok(())
}

/// What would be in the report, how it was saved, and why it was not.
fn the_report_of_a_problem_looks_as_stored() -> Result<(), NotMeasured> {
    let file = |name: &str, bytes, summary: &str| report::PreviewFile {
        name: name.into(),
        kind: report::FileKind::App,
        bytes,
        summary: summary.into(),
    };
    let reply = || report::PreviewReply {
        token: "1".into(),
        preview: report::Preview {
            files: vec![
                file("manifest.json", 1_420, "What the report holds"),
                file("description.txt", 38, "Your description (38 characters)"),
                file("system.json", 812, "The system, the memory and the processor"),
                file("settings.json", 2_310, "Your settings"),
                file("logs/sample.log", 1_840_000, "The last 2 MB of the log"),
            ],
            total_bytes: 1_844_580,
            redactions: report::RedactionCounts {
                secrets: 1,
                home_paths: 214,
                user_names: 12,
                names: 31,
                ..report::RedactionCounts::default()
            },
            notes: vec!["The agent's older log can't be read.".into()],
        },
    };
    let saved = report::SaveOutcome::Saved(report::Saved {
        path: "/Users/ann/Desktop/sample-report-2026-12-31.zip".into(),
        bytes: 184_200,
        files: 5,
        names: report::NameList::Written {
            path: "/Users/ann/Library/Logs/sample/sample-names.txt".into(),
            missing: 0,
        },
    });
    let failed = report::SaveOutcome::Failed {
        message: "The disk is full. Free some space, or choose another folder.".into(),
    };
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        for (name, ended, shows) in [
            ("", None, "save-report"),
            ("-saved", Some(&saved), "done"),
            ("-failed", Some(&failed), "save-report"),
        ] {
            studio.update(|cx| drop(report::pretend(reply(), ended.cloned(), cx)));
            let window = studio.update(|cx| windows::get("report", cx)).unwrap();
            is_as_stored(&mut studio, window, &format!("report{name}{end}"), Meant::Part(shows))?;
            studio.update(|cx| windows::close("report", cx));
        }
    }
    Ok(())
}

/// The pages with their names, as icons, and over the page of a narrow window.
fn the_window_with_pages_looks_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    for (end, look) in [("", dark), ("-light", light)] {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        studio.update(paddock_sample::pages::show);
        let window = studio.update(|cx| windows::get("pages", cx)).unwrap();
        for (name, width, shows) in [
            ("pages", 960.0, "Overview"),
            ("pages-icons", 600.0, "Overview"),
            ("pages-over", 380.0, "sidebar-over"),
        ] {
            studio
                .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(width), px(440.0)))))
                .unwrap();
            studio.picture(window)?;
            if name == "pages-over" {
                studio.click(window, "sidebar");
            }
            studio.expects(window, shows);
            is_as_stored(&mut studio, window, &format!("{name}{end}"), Meant::Page("overview"))?;
        }
        // The command palette, as it opens and with a text.
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(960.0), px(440.0)))))
            .unwrap();
        studio.update(paddock_sample::commands::start).unwrap();
        studio.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
        for (name, keys) in [
            ("palette-pages", "secondary-p"),
            ("palette", "secondary-shift-p"),
            ("palette-found", "t h e"),
        ] {
            studio.press(window, keys);
            studio.expects(window, "palette");
            is_as_stored(&mut studio, window, &format!("{name}{end}"), Meant::Page("overview"))?;
        }
        studio.update(|cx| windows::close("pages", cx));
    }
    Ok(())
}

/// Around the card nothing is seen: the window is higher than its content.
fn the_popover_looks_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    for (name, look) in [("popover", dark), ("popover-light", light)] {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let icon = Rc::<Memory>::default();
        studio.update(|cx| paddock_sample::tray::start(cx, icon.give()));
        let display = studio.update(|cx| cx.primary_display()).unwrap().id();
        let rect = Rect {
            x: 500.0,
            y: 0.0,
            w: 30.0,
            h: 24.0,
        };
        icon.place.set(Some(Place { rect, display }));
        icon.send(Event::Click);
        studio.update(|_| {});
        let popover = studio.update(|cx| windows::get("tray", cx)).unwrap();
        is_as_stored(&mut studio, popover, name, Meant::Part("show"))?;
        studio.update(tray::close_popover);
    }
    Ok(())
}

/// Two messages and the count of the older ones: an error that is cut and whose button failed, and one shown in full.
fn the_messages_look_as_stored() -> Result<(), NotMeasured> {
    for (end, theme, contrast) in [
        ("", "dark", "standard"),
        ("-light", "light", "standard"),
        ("-contrast", "dark", "more"),
    ] {
        let mut studio = Studio::new(Look::new(Accent::GRAPHITE), gpui::assets::Assets);
        let icon = Rc::<Memory>::default();
        studio.update(|cx| {
            drop(paddock_sample::start(cx, icon.give(), |_| Arc::<FakeToaster>::default(), login::Memory::default()).unwrap())
        });
        studio.update(|cx| {
            drop(settings::change(
                "pd.appearance",
                json!({ "theme": theme, "contrast": contrast }),
                cx,
            ))
        });
        let window = studio.update(|cx| windows::get("main", cx)).unwrap();
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(1000.0), px(640.0)))))
            .unwrap();
        studio.update(|cx| ["copied", "update", "space", "save"].map(|name| paddock_sample::notices::post(name, cx)));
        studio.picture(window)?;
        // The place "Messages", then "Save again" and "Show all" of the last message.
        studio.click(window, "Messages");
        studio.click(window, "Save again");
        is_as_stored(&mut studio, window, &format!("messages{end}"), Meant::Page("notices"))?;
        studio.click(window, "Show all");
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(420.0), px(560.0)))))
            .unwrap();
        is_as_stored(&mut studio, window, &format!("messages-narrow{end}"), Meant::Page("notices"))?;
        studio.update(|cx| windows::close("main", cx));
    }
    Ok(())
}

/// The whole day, and one part of it with the cursor.
/// Read and new messages with their buttons, a long text, one that came three times, and the list without any.
fn the_past_messages_look_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let light = Look {
        scheme: Scheme::Light,
        ..dark
    };
    for (end, look) in [("", dark), ("-light", light)] {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        // 28 December 2026, 08:00 in UTC.
        let clock = Arc::new(FakeClock::at_wall_ms(1_798_444_800_000));
        let wall = clock.clone();
        studio.update(|cx| {
            let program = Program {
                clock: wall,
                ..paddock_sample::notices::program()
            };
            notices::start(program, Arc::<FakeToaster>::default(), cx);
        });
        let page = Rc::new(OnceCell::new());
        let shown = page.clone();
        let window = studio.open(900.0, 560.0, move |_, cx| {
            let past = cx.new(|cx| Past(cx.new(in_utc)));
            let _ = shown.set(past.downgrade());
            past
        });
        is_as_stored(&mut studio, window, &format!("past-empty{end}"), Meant::Part("list-empty"))?;
        for name in ["copied", "update", "space", "copied", "save", "copied"] {
            studio.update(|cx| paddock_sample::notices::post(name, cx));
            clock.advance_ms(47 * 60_000);
            if name == "space" {
                // The person saw these three and comes again.
                studio.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
                studio.picture(window)?;
                studio.update(|cx| {
                    let page = page.get().unwrap().upgrade().unwrap();
                    page.update(cx, |page, cx| page.0 = cx.new(in_utc));
                });
            }
        }
        studio.update(|cx| window.update(cx, |_, w, _| w.refresh())).unwrap();
        is_as_stored(&mut studio, window, &format!("past{end}"), Meant::Part("list-clear"))?;
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(420.0), px(560.0)))))
            .unwrap();
        is_as_stored(&mut studio, window, &format!("past-narrow{end}"), Meant::Part("list-clear"))?;
    }
    Ok(())
}

/// In groups, with the message that the person was led to, and with the choice of sources open.
fn the_past_messages_in_groups_look_as_stored() -> Result<(), NotMeasured> {
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        // 28 December 2026, 08:00 in UTC.
        let clock = Arc::new(FakeClock::at_wall_ms(1_798_444_800_000));
        let program = Program {
            clock: clock.clone(),
            ..paddock_sample::notices::program()
        };
        let system = Arc::<FakeToaster>::default();
        let toaster = system.clone();
        studio.update(|cx| {
            notices::start(program, toaster, cx);
            notices::lead_to_list("Show in past messages", |_, _| {}, cx);
        });
        // Nobody has a window of the program open, so the system shows them.
        for name in ["copied", "update", "space", "save"] {
            studio.update(|cx| paddock_sample::notices::post(name, cx));
            clock.advance_ms(47 * 60_000);
        }
        let window = studio.open(900.0, 620.0, |_, cx| {
            cx.new(|cx| Past(cx.new(|cx| paddock_sample::notices::past(cx).in_zone(TimeZone::UTC))))
        });
        // On the newest, which is about the file that was not saved.
        assert!(system.click(NoticeId(4), Target::Toast));
        studio.update(|cx| window.update(cx, |_, w, _| w.refresh())).unwrap();
        is_as_stored(&mut studio, window, &format!("past-groups{end}"), Meant::Part("list-marked-4"))?;
        studio.click(window, "list-source");
        studio.click(window, "list-source-files");
        // Opened again, so that the tick stands still.
        studio.press(window, "escape");
        studio.click(window, "list-source");
        is_as_stored(
            &mut studio,
            window,
            &format!("past-groups-chosen{end}"),
            Meant::Part("list-source-panel"),
        )?;
        // Two of them in a window that has no room for them all.
        studio.click(window, "list-source-updates");
        studio.press(window, "escape");
        studio
            .update(|cx| window.update(cx, |_, w, _| w.resize(size(px(420.0), px(240.0)))))
            .unwrap();
        studio.click(window, "list-source");
        is_as_stored(
            &mut studio,
            window,
            &format!("past-groups-narrow{end}"),
            Meant::Part("list-source-panel"),
        )?;
    }
    Ok(())
}

/// The last main window closes, and the program doesn't know what that means.
fn the_question_of_the_last_window_looks_as_stored() -> Result<(), NotMeasured> {
    for (end, look) in looks() {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let icon = Rc::<Memory>::default();
        studio.update(|cx| {
            paddock_sample::tray::start(cx, icon.give());
            windows::on_last_close(|_| windows::OnClose::Ask, |_, _| {}, cx);
        });
        let main = studio.open(1000.0, 640.0, |window, cx| {
            windows::main(window, cx);
            cx.new(|cx| Page::new(window, cx))
        });
        studio.update(|cx| windows::ask_to_close(main, cx));
        let question = studio.update(|cx| blocking(main.window_id(), cx)).expect("the program asks");
        is_as_stored(&mut studio, question, &format!("last-window{end}"), Meant::Part("remember"))?;
    }
    Ok(())
}

fn in_utc(cx: &mut Context<List>) -> List {
    List::new(cx).in_zone(TimeZone::UTC)
}

/// A page with the list.
struct Past(gpui::Entity<List>);

impl Render for Past {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        div()
            .size_full()
            .p(t.space.s6)
            .bg(t.colors.bg)
            .text_color(t.colors.text)
            .child(self.0.clone())
    }
}

fn the_charts_look_as_stored() -> Result<(), NotMeasured> {
    let dark = Look::new(Accent::GRAPHITE);
    let of = |scheme, contrast| Look { scheme, contrast, ..dark };
    let looks = [
        ("", dark),
        ("-light", of(Scheme::Light, Contrast::Standard)),
        ("-contrast", of(Scheme::Dark, Contrast::More)),
        ("-contrast-light", of(Scheme::Light, Contrast::More)),
    ];
    for (end, look) in looks {
        let mut studio = Studio::new(look, gpui::assets::Assets);
        let axis = Rc::new(OnceCell::new());
        let shown = axis.clone();
        let window = studio.open(1200.0, 1240.0, move |_, cx| {
            let charts = cx.new(Charts::new);
            let _ = shown.set(charts.read(cx).axis().downgrade());
            charts
        });
        is_as_stored(&mut studio, window, &format!("charts{end}"), Meant::Part("chart"))?;
        studio.update(|cx| {
            let axis = axis.get().unwrap().upgrade().unwrap();
            axis.update(cx, |axis, cx| {
                let from = axis.seen().0;
                axis.show(from + 7.0 * 3.6e6, from + 16.0 * 3.6e6);
                axis.point_to(Some(from as i64 + 12 * 3_600_000));
                cx.notify();
            });
        });
        is_as_stored(&mut studio, window, &format!("charts-part{end}"), Meant::Part("chart"))?;
    }
    Ok(())
}

fn main_and_dialogs(end: &str, look: Look) -> Result<(), NotMeasured> {
    let mut studio = Studio::new(look, gpui::assets::Assets);
    let main = studio.open(1200.0, 720.0, |window, cx| cx.new(|cx| Main::new(window, cx)));
    is_as_stored(&mut studio, main, &format!("main-window{end}"), Meant::Page("parts"))?;
    let question = Question {
        title: "Close the workspace?".into(),
        message: "Two files have changes that are not saved. Discard them, and they are gone.".into(),
        choices: vec![
            Choice::new("save", "Save files"),
            Choice::new("discard", "Discard changes").destroys(),
        ],
    };
    let answer = studio.update(|cx| ask(main, question, cx));
    let dialog = studio.update(|cx| blocking(main.window_id(), cx)).unwrap();
    is_as_stored(&mut studio, dialog, &format!("dialog{end}"), Meant::Part("discard"))?;
    is_as_stored(&mut studio, main, &format!("main-window-waits{end}"), Meant::Page("parts"))?;
    // GPUI ends the test when a view is still held, and lets go of one only at the end of an update.
    studio.update(|cx| windows::close_window(dialog, cx));
    assert!(answer.is_ready(), "the dialog is still open");
    studio.update(|_| drop(answer));
    Ok(())
}

/// As one that finds out with a dialog open that nothing can be drawn here.
fn a_test_that_ends_early_closes_its_dialog() -> Result<(), NotMeasured> {
    let mut studio = Studio::new(Look::new(Accent::GRAPHITE), gpui::assets::Assets);
    let main = studio.open(1200.0, 720.0, |window, cx| cx.new(|cx| Main::new(window, cx)));
    let question = Question {
        title: "Close the workspace?".into(),
        message: "Two files have changes that are not saved.".into(),
        choices: vec![Choice::new("save", "Save files")],
    };
    let answer = studio.update(|cx| ask(main, question, cx));
    assert!(studio.update(|cx| blocking(main.window_id(), cx)).is_some());
    drop(studio);
    assert!(answer.is_ready(), "the dialog is still open");
    Ok(())
}

/// The places of all pages stand in the bar at the left whichever is shown, so a word of them proves nothing.
fn a_picture_of_another_page_is_refused() -> Result<(), NotMeasured> {
    let mut studio = Studio::new(Look::new(Accent::GRAPHITE), gpui::assets::Assets);
    let main = studio.open(1200.0, 720.0, |window, cx| cx.new(|cx| Main::new(window, cx)));
    studio.expects(main, "Messages");
    studio.is_meant(main, Meant::Page("parts"));
    for wrong in [Meant::Page("notices"), Meant::Part("Messages")] {
        let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| studio.is_meant(main, wrong)));
        assert!(taken.is_err(), "{wrong:?}");
    }
    studio.click(main, "Messages");
    studio.is_meant(main, Meant::Page("notices"));
    Ok(())
}

fn a_planted_colour_turns_the_picture_red() -> Result<(), NotMeasured> {
    let look = Look::new(Accent::GRAPHITE);
    let (once, again) = (first_page(look)?, first_page(look)?);
    assert_eq!(difference(&once, &again), 0, "the same look gives two pictures");
    // One step of blue in the accent.
    let accent = Accent {
        dark: Shade {
            fill: Accent::GRAPHITE.dark.fill + 1,
            ..Accent::GRAPHITE.dark
        },
        ..Accent::GRAPHITE
    };
    assert!(
        difference(&once, &first_page(Look { accent, ..look })?) > 0,
        "another colour was not seen"
    );
    Ok(())
}
