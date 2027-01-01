//! What a frame of the table costs: 50 million rows, 1,000 new ones each second for ten minutes, while a hand scrolls. Ten frames are drawn
//! for each second, without waiting between them. A window in memory; nothing is shown.
//!
//! `cargo run --release --example rows`

#![allow(clippy::expect_used, reason = "a measurement ends at its first fault")]

extern crate paddock_kit as gpui;

use debrief_view::prepared_rows::{Lines, A_SECOND, SECONDS};
use gpui::table::{Column, Table};
use gpui::test::TestWindowExt as _;
use gpui::test_support::pictures::Studio;
use gpui::theme::{Accent, Look};
use gpui::AppContext as _;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const FRAMES: u64 = 10;

fn main() {
    println!("ms for a whole frame of GPUI, {SECONDS} s of rows, {FRAMES} frames each");
    println!("order          median  99 of 100  slowest  texts a frame");
    for newest_first in [true, false] {
        let mut studio = Studio::new(Look::new(Accent::GRAPHITE), ());
        let kept = Rc::new(RefCell::new(None));
        let keep = kept.clone();
        let lines = Lines::new(newest_first);
        let asked = lines.asked.clone();
        let window = studio.open(1_200.0, 900.0, move |_, cx| {
            let columns = vec![
                Column::new("number", "Number"),
                Column::new("level", "Level"),
                Column::new("source", "Source"),
                Column::new("message", "Message"),
            ];
            let table = cx.new(|cx| Table::new(lines, columns, cx).hold());
            *keep.borrow_mut() = Some(table.clone());
            table
        });
        let table = kept.borrow_mut().take().expect("the table was made");
        let mut times: Vec<Duration> = Vec::new();
        asked.set(0);
        for second in 0..SECONDS {
            for frame in 0..FRAMES {
                let began = Instant::now();
                studio.update(|cx| {
                    table.update(cx, |table, cx| {
                        if frame == 0 {
                            table.change(cx, |lines| lines.count += A_SECOND);
                        }
                        // Each frame shows rows that were never in view: the worst that a hand can do.
                        let place = (second * FRAMES + frame + 1) * 7_919;
                        table.select(Some(place), cx);
                    });
                    window
                        .update(cx, |_, window, cx| window.render_frame(cx))
                        .expect("the window is open");
                });
                times.push(began.elapsed());
            }
        }
        times.sort_unstable();
        let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1e3;
        let order = if newest_first { "newest first" } else { "oldest first" };
        println!(
            "{order:<12} {:>8.2} {:>10.2} {:>8.2} {:>14}",
            at(50),
            at(99),
            at(100),
            asked.get() / times.len() as u64
        );
    }
}
