//! Icons that the program draws itself, to look at them in the real menu bar or taskbar: up to 32, with a new value each second.

use crate::card::{card, column, row, text};
use gpui::button::{Button, Kind};
use gpui::theme::Theme;
use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Task, Window};
use paddock_desktop::tray::{Drawn, Item, MAX_ITEMS, heights, set_items};
use std::time::Duration;

const STEP: Duration = Duration::from_secs(1);

/// The place with the drawn icons.
#[derive(Default)]
pub struct Icons {
    count: usize,
    second: usize,
    /// Why the system didn't take them.
    failed: Option<SharedString>,
    /// Draws them again each second.
    live: Option<Task<()>>,
}

impl Icons {
    fn show(&mut self, count: usize, cx: &mut Context<Self>) {
        self.count = count;
        self.draw(cx);
        self.live = (count > 0).then(|| {
            cx.spawn(async move |icons, cx| {
                loop {
                    cx.background_executor().timer(STEP).await;
                    let drawn = icons.update(cx, |icons, cx| {
                        icons.second += 1;
                        icons.draw(cx);
                    });
                    if drawn.is_err() {
                        return;
                    }
                }
            })
        });
    }

    fn draw(&mut self, cx: &mut Context<Self>) {
        let items = (0..self.count).map(|n| item(n, (self.second * 7 + n * 13) % 101)).collect();
        self.failed = set_items(items, cx)
            .err()
            .map(|e| format!("The system refused an icon: {e:#}").into());
        cx.notify();
    }
}

fn item(number: usize, percent: usize) -> Item {
    // The second one has more to say than Windows shows.
    let more = if number == 1 {
        ", and this goes on".repeat(12)
    } else {
        String::new()
    };
    Item {
        id: format!("value-{number}"),
        tooltip: format!("Value {}: {percent} %{more}", number + 1),
        pictures: heights().into_iter().map(|height| gauge(height, percent)).collect(),
        shape_only: true,
    }
}

/// A square with an edge, filled from below.
fn gauge(size: u32, percent: usize) -> Drawn {
    // macOS colours the shape. Elsewhere this blue is seen on a dark and on a light taskbar.
    let color = if cfg!(target_os = "macos") { [0, 0, 0] } else { [0x3b, 0x82, 0xf6] };
    let inside = size.saturating_sub(4).max(1);
    let full = inside * u32::try_from(percent).unwrap_or(100) / 100;
    let pixels = (0..size).flat_map(|y| (0..size).map(move |x| (x, y)));
    let rgba = pixels.flat_map(|(x, y)| {
        let edge = x == 0 || y == 0 || x == size - 1 || y == size - 1;
        let filled = (2..size - 2).contains(&x) && (size - 2 - full..size - 2).contains(&y);
        let [r, g, b] = color;
        [r, g, b, if edge || filled { 255 } else { 0 }]
    });
    Drawn {
        width: size,
        height: size,
        rgba: rgba.collect(),
    }
}

impl Render for Icons {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *Theme::get(cx);
        let choice = |id, label, count| {
            Button::new(id, Kind::Ordinary, label)
                .chosen(self.count == count)
                .on_click(cx.listener(move |icons, _, _, cx| icons.show(count, cx)))
        };
        let buttons = row(t.space.s2)
            .child(choice("icons-0", "The program's own", 0))
            .child(choice("icons-1", "One value", 1))
            .child(choice("icons-4", "Four values", 4))
            .child(choice("icons-32", "32 values", MAX_ITEMS));
        let hint = "The icons stand in the menu bar or the taskbar and change each second, with the text under the pointer.";
        let failed = self
            .failed
            .clone()
            .map(|why| text(t.text.body).text_color(t.colors.danger).child(why));
        column(t.density.card_gap).p(t.space.s6).child(
            card("Icons", cx)
                .child(text(t.text.body).child(hint))
                .child(buttons)
                .children(failed),
        )
    }
}
