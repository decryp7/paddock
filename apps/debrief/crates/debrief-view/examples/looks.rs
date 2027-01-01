//! Pictures of the timeline in each of its states, light and dark, for a person to look at. Windows in memory; nothing is shown.
//!
//! `cargo run --example looks -- <folder>`

#![allow(clippy::expect_used, reason = "a picture that can't be made ends the program")]

extern crate paddock_kit as gpui;

mod stage;

use debrief_view::timeline::prepared::{Delay, Often, Prepared, CALM, FROM};
use debrief_view::timeline::step::Step;
use debrief_view::timeline::view::Span;
use gpui::theme::{Accent, Look, Scheme};
use stage::Stage;
use std::path::PathBuf;

const HOUR: i64 = 3_600_000_000;
/// A reason that is longer than the window is wide.
const LONG_REASON: &str = "The file /srv/a-folder-with-a-long-name/another-folder-with-a-long-name/and-one-more/worker.log of 27 December 2026 could not be read from its third part on: another program holds it, and it was still held after five tries. Close that program and try again.";

/// Errors only in one hour in the middle of the week: each so-many-th event there.
fn one_hour(store: &Prepared, every: u64) {
    let from = FROM + 84 * HOUR;
    store.often.set(Often {
        errors: u64::MAX,
        burst: Some((Span::new(from, from + HOUR), every)),
        ..CALM
    });
}

/// The hours around that hour.
fn closer(stage: &mut Stage) {
    look_at(stage, 81, 6);
    stage.settle();
}

fn look_at(stage: &mut Stage, from: i64, hours: i64) {
    let span = Span::new(FROM + from * HOUR, FROM + (from + hours) * HOUR);
    stage.with(|line, cx| line.turn(cx, |view| view.show(span)));
}

/// A name, what the store is like before the first question, and what happens when all is there.
type State = (&'static str, fn(&Prepared), fn(&mut Stage));

const STATES: [State; 14] = [
    ("the whole week", |_| {}, |_| {}),
    ("six usual hours", |_| {}, closer),
    ("one lane is damaged", |store| store.damaged.set(Some(0)), |_| {}),
    ("the minimap is not known", |store| store.together_fails.set(true), |_| {}),
    ("the first moment", |store| store.delay.set(Delay::Never), |_| {}),
    ("the list failed", |store| store.list_fails.set(Some("The disk is full.")), |_| {}),
    ("the bars failed", |store| store.fails.set(Some("The disk is full.")), |_| {}),
    (
        "the bars failed for a long reason",
        |store| store.fails.set(Some(LONG_REASON)),
        |_| {},
    ),
    (
        "rough, and details are on their way",
        |_| {},
        |stage| {
            stage.store.delay.set(Delay::Never);
            look_at(stage, 84, 1);
            stage.draw();
        },
    ),
    (
        "rough, and there are no finer counts",
        |store| store.finest.set(Some(Step::at_least(600e6))),
        closer,
    ),
    ("one hour with few errors, the week", |store| one_hour(store, 5_000), |_| {}),
    ("one hour with few errors, six hours", |store| one_hour(store, 5_000), closer),
    ("one bad hour, the week", |store| bad_hour(store), |_| {}),
    ("one bad hour, six hours", |store| bad_hour(store), closer),
];

/// A usual log with one error in a thousand events, and an hour with three in a hundred.
fn bad_hour(store: &Prepared) {
    one_hour(store, 33);
    store.often.set(Often {
        errors: CALM.errors,
        ..store.often.get()
    });
}

fn main() {
    let folder = PathBuf::from(std::env::args().nth(1).expect("a folder for the pictures"));
    for (scheme, light) in [(Scheme::Light, "light"), (Scheme::Dark, "dark")] {
        for (name, prepare, then) in STATES {
            let look = Look {
                scheme,
                ..Look::new(Accent::GRAPHITE)
            };
            let mut stage = Stage::new(look, prepare);
            stage.draw();
            if stage.store.delay.get() != Delay::Never {
                stage.settle();
            }
            then(&mut stage);
            stage.picture(&folder, &format!("{name}, {light}"));
        }
    }
}
