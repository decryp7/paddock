//! Measurement: pictures of the table with several chosen rows, marks, and rows that aren't loaded.
use gpui::select::selectable;
use gpui::table::{Ask, Column, Lines, Mark, Order, Rows, Sort, Table, To, Width};
use gpui::test_support::pictures::Studio;
use gpui::theme::{Accent, Look, Scheme, Theme};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, Modifiers, ParentElement, Render, SharedString, Styled, Task, Window, div,
    px,
};
use std::cmp::Ordering;
use std::ops::Range;

struct Log {
    all: u64,
    loaded: Range<u64>,
}
impl Rows for Log {
    type Key = u64;
    fn count(&self) -> u64 {
        self.all
    }
    fn key(&self, p: u64) -> Option<u64> {
        self.loaded.contains(&p).then_some(p)
    }
    fn place(&self, k: &u64) -> Option<u64> {
        self.key(*k)
    }
    fn order(&self, a: &u64, b: &u64) -> Option<Ordering> {
        Some(a.cmp(b))
    }
    fn whole(&self) -> bool {
        self.loaded == (0..self.all)
    }
    fn text(&self, p: u64, c: &'static str, _: &App) -> SharedString {
        match c {
            "time" => format!("09:{:02}:{:02}.{:03}", p / 60 % 60, p % 60, p * 37 % 1000).into(),
            "level" => ["Information", "Warning", "Error", "Debug"][(p * 7 % 11 % 4) as usize].into(),
            "message" => format!("Query {} took {} ms", p + 1, p * 13 % 900).into(),
            _ => ["200", "404", "500"][(p % 3) as usize].into(),
        }
    }
    fn cell(&self, p: u64, c: &'static str, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        (c == "message").then(|| selectable("message", self.text(p, c, cx)).into_any_element())
    }
    fn go(&mut self, _: &To<u64>, _: &mut Context<Table<Self>>) -> bool {
        true
    }
    fn lines(&mut self, _: Ask<u64>, cx: &mut Context<Table<Self>>) -> Option<Task<Result<Lines<u64>, SharedString>>> {
        Some(cx.spawn(async |_, _| std::future::pending().await))
    }
    fn mark(&self, p: u64, cx: &App) -> Option<Mark> {
        let c = Theme::get(cx).colors;
        match p % 5 {
            1 => Some(Mark {
                color: c.danger,
                sign: "S".into(),
                name: "Slow queries".into(),
            }),
            3 => Some(Mark {
                color: c.accent,
                sign: "W".into(),
                name: "Web".into(),
            }),
            _ => None,
        }
    }
    fn drag(&self, p: u64, cx: &App) -> Option<SharedString> {
        Some(self.text(p, "message", cx))
    }
    fn sort(&mut self, _: Sort, _: &mut App) {}
}
struct Page(Entity<Table<Log>>);
impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        div()
            .size_full()
            .bg(t.colors.surface_1)
            .text_color(t.colors.text)
            .child(self.0.clone())
    }
}
fn later(s: &mut Studio) {
    s.update(|cx| cx.background_executor().advance_clock(std::time::Duration::from_millis(400)));
}
pub(crate) fn pictures() -> Result<(), gpui::test_support::pictures::NotMeasured> {
    for (name, scheme) in [("dark", Scheme::Dark), ("light", Scheme::Light)] {
        let mut studio = Studio::new(
            Look {
                scheme,
                ..Look::new(Accent::BLUE)
            },
            gpui::assets::Assets,
        );
        let mut shows =
            |all: u64, loaded: Range<u64>, act: &dyn Fn(&mut Studio, gpui::AnyWindowHandle, &Entity<Table<Log>>), file: &str| {
                let mut table = None;
                let window = studio.open(820., 360., |_, cx| {
                    let columns = vec![
                        Column::new("time", "Time").always().width(Width::Fixed(110.)).sorts(Order::Up),
                        Column::new("level", "Level").width(Width::Fixed(100.)),
                        Column::new("message", "Message")
                            .selects_text()
                            .width(Width::Share { share: 1., least: 200. }),
                        Column::named("http.status", "http.status")
                            .width(Width::Fixed(130.))
                            .sorts(Order::Up)
                            .removable(),
                    ];
                    let t = cx.new(|cx| Table::new(Log { all, loaded }, columns, cx).ranges().marks().saves());
                    table = Some(t.clone());
                    cx.new(|_| Page(t))
                });
                studio.picture(window).unwrap();
                act(&mut studio, window, &table.unwrap());
                let mut png = std::io::Cursor::new(Vec::new());
                studio
                    .picture(window)
                    .unwrap()
                    .write_to(&mut png, gpui::test_support::image::ImageFormat::Png)
                    .unwrap();
                for line in png.into_inner().chunks(512) {
                    let hex: String = line.iter().map(|b| format!("{b:02x}")).collect();
                    eprintln!("PIC {name}-{file} {hex}");
                }
            };
        shows(
            200,
            0..200,
            &|s, w, _| {
                s.click(w, "row-2");
                s.press(w, "shift-down shift-down");
            },
            "several-chosen",
        );
        shows(
            200,
            0..200,
            &|s, w, _| {
                s.click(w, "row-1");
                s.click(w, "title-http.status");
            },
            "sorted",
        );
        shows(
            50_000_000,
            0..500,
            &|s, w, _| {
                s.click(w, "row-2");
                s.press(w, "end");
                later(s);
            },
            "looks-for-a-row",
        );
        shows(50_000_000, 0..6, &|_, _, _| {}, "not-loaded");
        shows(
            50_000_000,
            0..500,
            &|s, w, _| {
                s.click(w, "row-2");
                s.press(w, "shift-down secondary-c");
                later(s);
            },
            "copies",
        );
        shows(
            50_000_000,
            0..500,
            &|s, w, _| {
                s.click(w, "row-2");
                s.press(w, "secondary-a secondary-c");
            },
            "too-many",
        );
        shows(
            200,
            0..200,
            &|s, w, _| {
                let at = |x: f32, y: f32| gpui::point(px(x), px(y));
                let moves = |x, y| {
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: at(x, y),
                        pressed_button: Some(gpui::MouseButton::Left),
                        modifiers: Modifiers::default(),
                    })
                };
                let down = gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position: at(60., 100.),
                    button: gpui::MouseButton::Left,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                });
                for event in [down, moves(70., 110.), moves(300., 220.), moves(301., 220.)] {
                    s.update(|cx| {
                        w.update(cx, |_, w, cx| {
                            w.dispatch_event(event, cx);
                        })
                        .unwrap()
                    });
                }
            },
            "dragged",
        );
    }
    Ok(())
}
