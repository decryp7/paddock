//! Whether the view goes along with new rows (Debrief ADR 0072), for the list and for the timeline.
//!
//! Everything that a person does counts at once, in the order in which it happens. What takes time is only the answer of the store, and
//! [`super::block::Block::let_go`] forgets the question for it. So nothing late can pull the view back.

use crate::number::Number;
use crate::timeline::view;
use debrief_core::query::{Query, Times};
use serde_json::{json, Value};

/// The shortest and the longest time that somebody can choose, in minutes.
const MINUTES: (f64, f64) = (1.0, 7.0 * 24.0 * 60.0);
/// So many minutes stand in the field for it at the beginning.
const HALF_AN_HOUR: f64 = 30.0;

/// How much of the time is shown while the view goes along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Window {
    /// All of it.
    #[default]
    All,
    /// The last minute.
    One,
    /// The last five minutes.
    Five,
    /// The last quarter of an hour.
    Quarter,
    /// The last hour.
    Hour,
    /// As many minutes as somebody chose.
    Chosen,
}

impl Window {
    /// All that can be chosen, in the order of the menu.
    pub const ALL: [Self; 6] = [Self::One, Self::Five, Self::Quarter, Self::Hour, Self::Chosen, Self::All];

    /// What stands in the menu.
    pub fn words(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::One => "Last 1 min",
            Self::Five => "Last 5 min",
            Self::Quarter => "Last 15 min",
            Self::Hour => "Last 60 min",
            Self::Chosen => "Custom…",
        }
    }

    /// Its name in a saved workspace.
    fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::One => "1m",
            Self::Five => "5m",
            Self::Quarter => "15m",
            Self::Hour => "60m",
            Self::Chosen => "custom",
        }
    }
}

/// Why the view doesn't go along although new rows come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// Somebody switched it off.
    Off,
    /// Somebody chose a part of the time, by zooming for example.
    Paused,
}

/// What new rows ask of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    /// Show the newest rows.
    Newest,
    /// Take the new rows in, and leave those in view where they are.
    Keep,
    /// Leave everything as it is. The new rows are only counted.
    Count,
}

/// Whether the view goes along.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Follow {
    live: bool,
    hold: Option<Hold>,
    at_newest: bool,
    new: u64,
    window: Window,
    minutes: f64,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            live: false,
            hold: None,
            at_newest: false,
            new: 0,
            window: Window::All,
            minutes: HALF_AN_HOUR,
        }
    }
}

impl Follow {
    /// Whether the view goes along now.
    pub fn active(&self) -> bool {
        self.live && self.hold.is_none()
    }

    /// Why it doesn't, while new rows come.
    pub fn held(&self) -> Option<Hold> {
        self.hold.filter(|_| self.live)
    }

    /// So many rows came and aren't shown.
    pub fn new_rows(&self) -> Number {
        Number::exact(self.new)
    }

    /// Whether the view stays at the newest row.
    pub fn at_newest(&self) -> bool {
        self.at_newest
    }

    /// The chosen window, and the minutes for [`Window::Chosen`].
    pub fn window(&self) -> (Window, f64) {
        (self.window, self.minutes)
    }

    /// New rows come from now on, or none any more. What was only counted until then belongs to nobody.
    pub fn set_live(&mut self, live: bool) {
        if self.live != live {
            (self.live, self.new) = (live, 0);
        }
    }

    /// So many new rows came.
    pub fn came(&mut self, rows: u64) -> Round {
        if self.held().is_some() {
            self.new = self.new.saturating_add(rows);
            Round::Count
        } else if self.at_newest {
            Round::Newest
        } else {
            Round::Keep
        }
    }

    /// The person moved the view, and now the newest row is in it, or it isn't. Says whether they left it: then a question for the newest rows has
    /// to be forgotten.
    pub fn moved(&mut self, at_newest: bool) -> bool {
        let left = self.at_newest && !at_newest;
        self.at_newest = at_newest;
        left
    }

    /// The view doesn't go along any more.
    pub fn hold(&mut self, why: Hold) {
        // Somebody who switched it off has still switched it off, whether the zoom came before or after.
        if self.hold != Some(Hold::Off) {
            self.hold = Some(why);
        }
    }

    /// "12 new events" was clicked: they are shown once, and then the view holds as before.
    pub fn reveal(&mut self) -> Round {
        (self.at_newest, self.new) = (true, 0);
        Round::Newest
    }

    /// It was switched on, or "Resume" was clicked. The end is shown at once.
    pub fn resume(&mut self) -> Round {
        self.hold = None;
        self.reveal()
    }

    /// Another window was chosen. That ends a pause, but what somebody switched off stays off. The view stays where it is; when the question changes
    /// with it, [`Follow::restart`] follows.
    pub fn choose(&mut self, window: Window, minutes: f64) {
        self.window = window;
        if minutes.is_finite() {
            self.minutes = minutes.clamp(MINUTES.0, MINUTES.1);
        }
        if self.hold == Some(Hold::Paused) {
            (self.hold, self.new) = (None, 0);
        }
    }

    /// Another question, or another order: the view goes to the first row. This always holds, because the rows are others.
    pub fn restart(&mut self, newest_first: bool) {
        (self.at_newest, self.new) = (newest_first, 0);
    }

    /// Puts its part into the question of the window: while the view goes along, no fixed time, and the chosen length up to the newest event.
    pub fn apply(&self, query: &mut Query) {
        if !self.active() {
            if matches!(query.time, Times::Live { .. }) {
                query.time = Times::All;
            }
            return;
        }
        let last = |minutes: f64| Times::Live {
            last_ms: (minutes * 60_000.0).round() as i64,
        };
        query.time = match self.window {
            Window::All => Times::All,
            Window::One => last(1.0),
            Window::Five => last(5.0),
            Window::Quarter => last(15.0),
            Window::Hour => last(60.0),
            Window::Chosen => last(self.minutes),
        };
    }

    /// Whether the timeline goes along.
    pub fn timeline(&self) -> view::Follow {
        if self.active() {
            view::Follow::End
        } else {
            view::Follow::Off
        }
    }

    /// What is saved of it. A pause isn't: it belongs to a part of the time that somebody looked at.
    pub fn saved(&self) -> Value {
        json!({"follow": self.hold != Some(Hold::Off), "preset": self.window.name(), "customMinutes": self.minutes})
    }

    /// Reads it again. What makes no sense gets its standard value.
    pub fn restore(&mut self, saved: &Value) {
        let standard = Self::default();
        self.hold = (saved["follow"] == json!(false)).then_some(Hold::Off);
        let known = Window::ALL.into_iter().find(|window| saved["preset"] == json!(window.name()));
        self.window = known.unwrap_or(standard.window);
        let minutes = saved["customMinutes"].as_f64().filter(|minutes| minutes.is_finite());
        self.minutes = minutes.map_or(standard.minutes, |minutes| minutes.clamp(MINUTES.0, MINUTES.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::time_span::TimeSpan;

    fn live(at_newest: bool) -> Follow {
        Follow {
            live: true,
            at_newest,
            ..Follow::default()
        }
    }

    #[test]
    fn each_step_has_its_answer() {
        type Step = fn(&mut Follow) -> Option<Round>;
        let came: Step = |f| Some(f.came(3));
        let away: Step = |f| {
            f.moved(false);
            None
        };
        let back: Step = |f| {
            f.moved(true);
            None
        };
        let off: Step = |f| {
            f.hold(Hold::Off);
            None
        };
        let zoom: Step = |f| {
            f.hold(Hold::Paused);
            None
        };
        let reveal: Step = |f| Some(f.reveal());
        let resume: Step = |f| Some(f.resume());
        let quiet: Step = |f| {
            f.set_live(false);
            None
        };
        let again: Step = |f| {
            f.set_live(true);
            None
        };
        // At the newest row at the beginning, the steps, the last answer, and then: at the newest row, why it holds, new rows that aren't shown.
        type Case = (&'static str, bool, Vec<Step>, Option<Round>, (bool, Option<Hold>, u64));
        let cases: [Case; 15] = [
            ("it goes along", true, vec![came], Some(Round::Newest), (true, None, 0)),
            ("somebody looks elsewhere", false, vec![came], Some(Round::Keep), (false, None, 0)),
            (
                "the wheel leaves the end",
                true,
                vec![away, came],
                Some(Round::Keep),
                (false, None, 0),
            ),
            ("and comes back", true, vec![away, back, came], Some(Round::Newest), (true, None, 0)),
            (
                "switched off",
                true,
                vec![off, came, came],
                Some(Round::Count),
                (true, Some(Hold::Off), 6),
            ),
            (
                "zoomed",
                false,
                vec![zoom, came],
                Some(Round::Count),
                (false, Some(Hold::Paused), 3),
            ),
            ("off stays off", true, vec![off, zoom], None, (true, Some(Hold::Off), 0)),
            (
                "shown once",
                false,
                vec![off, came, reveal],
                Some(Round::Newest),
                (true, Some(Hold::Off), 0),
            ),
            (
                "then it holds again",
                false,
                vec![off, came, reveal, came],
                Some(Round::Count),
                (true, Some(Hold::Off), 3),
            ),
            ("on again", false, vec![off, came, resume], Some(Round::Newest), (true, None, 0)),
            (
                "resumed",
                false,
                vec![zoom, came, resume, came],
                Some(Round::Newest),
                (true, None, 0),
            ),
            (
                "the wheel after that wins",
                false,
                vec![zoom, resume, away, came],
                Some(Round::Keep),
                (false, None, 0),
            ),
            ("no live rows any more", false, vec![off, came, quiet], None, (false, None, 0)),
            (
                "live again, and still off",
                false,
                vec![off, quiet, again, came],
                Some(Round::Count),
                (false, Some(Hold::Off), 3),
            ),
            (
                "live twice changes nothing",
                false,
                vec![off, came, again],
                None,
                (false, Some(Hold::Off), 3),
            ),
        ];
        for (name, at_newest, steps, want, state) in cases {
            let mut follow = live(at_newest);
            let answer = steps.iter().map(|step| step(&mut follow)).last().flatten();
            assert_eq!(answer, want, "{name}");
            assert_eq!((follow.at_newest(), follow.held(), follow.new), state, "{name}");
        }
    }

    #[test]
    fn two_steps_in_each_order_have_their_answer() {
        type Step = (&'static str, fn(&mut Follow));
        let steps: [Step; 7] = [
            ("zoom", |f| f.hold(Hold::Paused)),
            ("off", |f| f.hold(Hold::Off)),
            ("on", |f| _ = f.resume()),
            ("window", |f| f.choose(Window::Five, 30.0)),
            ("rows", |f| _ = f.came(3)),
            ("leave", |f| _ = f.moved(false)),
            ("return", |f| _ = f.moved(true)),
        ];
        // The first step stands at the left, the second above. In each answer: ^ at the newest row or v elsewhere, then o off, p paused or - going
        // along, then the new rows that aren't shown.
        let want = [
            //          zoom   off    on     window rows   leave  return
            ("zoom", ["^p0", "^o0", "^-0", "^-0", "^p3", "vp0", "^p0"]),
            ("off", ["^o0", "^o0", "^-0", "^o0", "^o3", "vo0", "^o0"]),
            ("on", ["^p0", "^o0", "^-0", "^-0", "^-0", "v-0", "^-0"]),
            ("window", ["^p0", "^o0", "^-0", "^-0", "^-0", "v-0", "^-0"]),
            ("rows", ["^p0", "^o0", "^-0", "^-0", "^-0", "v-0", "^-0"]),
            ("leave", ["vp0", "vo0", "^-0", "v-0", "v-0", "v-0", "^-0"]),
            ("return", ["^p0", "^o0", "^-0", "^-0", "^-0", "v-0", "^-0"]),
        ];
        for ((first, row), (name, one)) in want.into_iter().zip(steps) {
            assert_eq!(first, name);
            for (want, (second, two)) in row.into_iter().zip(steps) {
                let mut follow = live(true);
                one(&mut follow);
                two(&mut follow);
                let place = if follow.at_newest() { '^' } else { 'v' };
                let why = match follow.held() {
                    Some(Hold::Off) => 'o',
                    Some(Hold::Paused) => 'p',
                    None => '-',
                };
                assert_eq!(format!("{place}{why}{}", follow.new), want, "{first}, then {second}");
                // Only what somebody switched off is off at the next start too.
                assert_eq!(follow.saved()["follow"], json!(why != 'o'), "{first}, then {second}");
            }
        }
    }

    #[test]
    fn only_leaving_the_newest_row_forgets_the_question_for_it() {
        for (before, after, left) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
            (false, true, false),
        ] {
            assert_eq!(live(before).moved(after), left, "{before} {after}");
        }
    }

    #[test]
    fn another_question_begins_at_the_first_row() {
        for (newest_first, want) in [(true, Round::Newest), (false, Round::Keep)] {
            let mut follow = live(!newest_first);
            follow.restart(newest_first);
            assert_eq!(follow.came(1), want);
        }
    }

    #[test]
    fn the_question_goes_along_only_while_it_should() {
        let fixed = Times::During(TimeSpan::holding(1, 2));
        let asked_at = |time: Times, change: fn(&mut Follow)| {
            let mut follow = live(true);
            change(&mut follow);
            let mut query = Query { time, ..Query::default() };
            follow.apply(&mut query);
            (query.time, follow.timeline())
        };
        let asked = |change| asked_at(fixed, change);
        let last = |last_ms| Times::Live { last_ms };
        let (end, off) = (view::Follow::End, view::Follow::Off);
        assert_eq!(asked(|_| ()), (Times::All, end));
        assert_eq!(asked(|f| f.choose(Window::Five, f64::NAN)), (last(300_000), end));
        assert_eq!(asked(|f| f.choose(Window::Chosen, 2.5)), (last(150_000), end));
        assert_eq!(asked(|f| f.choose(Window::Chosen, 0.0)), (last(60_000), end));
        assert_eq!(asked(|f| f.choose(Window::Chosen, f64::NAN)), (last(1_800_000), end));
        assert_eq!(asked(|f| f.hold(Hold::Paused)), (fixed, off));
        assert_eq!(asked(|f| f.set_live(false)), (fixed, off));
        // The sliding time ends with the view that goes along.
        assert_eq!(asked_at(last(7), |f| f.hold(Hold::Off)), (Times::All, off));
        // Choosing a window ends a pause, and nothing else.
        let chosen = |why| {
            let mut follow = live(true);
            follow.hold(why);
            follow.choose(Window::One, 9.0);
            (follow.held(), follow.window())
        };
        assert_eq!(chosen(Hold::Paused), (None, (Window::One, 9.0)));
        assert_eq!(chosen(Hold::Off), (Some(Hold::Off), (Window::One, 9.0)));
        // The rows that came meanwhile are shown with it.
        let mut follow = live(true);
        follow.hold(Hold::Paused);
        follow.came(3);
        follow.choose(Window::One, 9.0);
        assert_eq!(follow.new_rows(), Number::exact(0));
    }

    #[test]
    fn it_is_saved_and_nonsense_gets_the_standard_values() {
        let read = |saved: Value| {
            let mut follow = Follow::default();
            follow.restore(&saved);
            (follow.hold, follow.window, follow.minutes)
        };
        for window in Window::ALL {
            let mut follow = live(true);
            follow.choose(window, 45.0);
            assert_eq!(read(follow.saved()), (None, window, 45.0));
        }
        let mut off = live(true);
        off.hold(Hold::Off);
        assert_eq!(off.saved(), json!({"follow": false, "preset": "all", "customMinutes": 30.0}));
        assert_eq!(read(off.saved()).0, Some(Hold::Off));
        let mut paused = live(true);
        paused.hold(Hold::Paused);
        assert_eq!(read(paused.saved()).0, None);
        for nonsense in [json!(null), json!(7), json!({"follow": "no", "preset": "2m", "customMinutes": "9"})] {
            assert_eq!(read(nonsense), (None, Window::All, 30.0));
        }
        assert_eq!(read(json!({"customMinutes": 1e9})).2, 10_080.0);
    }
}
