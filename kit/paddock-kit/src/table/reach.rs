//! Rows that aren't here: a list can have 50 million rows, of which the program has loaded some hundred. What a person does with the others, the
//! program does in the background. The table says so, offers to stop it, and says when something couldn't be had.

use super::{COPY_MOST, Choice, Event, How, Part, Rows, State, Table};
use crate::button::{Button, Kind};
use crate::number::Region;
use crate::text::t;
use crate::theme::{Contrast, Theme};
use gpui::prelude::FluentBuilder;
use gpui::{App, ClipboardItem, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Task, div, px};
use std::ops::Range;
use std::time::Duration;

/// What is over sooner than this isn't worth a word.
const SOON: Duration = Duration::from_millis(300);
/// So many rows are asked for at once to be copied.
pub const COPY_AT_ONCE: usize = 500;

/// Where a way to a row begins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin<K> {
    /// At the first row.
    Start,
    /// At the last row.
    End,
    /// At the row with this place.
    Place(u64),
    /// At this row.
    Row(K),
}

/// The way to a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct To<K> {
    /// From here,
    pub from: Origin<K>,
    /// so many rows down, or up when it is less than 0.
    pub by: i64,
}

/// How a way to a row begins.
#[must_use = "the program says it when the row is not in the list"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// The row is here, and is chosen.
    Here,
    /// The program brings it.
    OnItsWay,
    /// It is not in this list.
    NotInList,
}

/// A question for the texts of chosen rows, to copy them.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask<K> {
    /// Which rows.
    pub choice: Choice<K>,
    /// Only those that stand below this one.
    pub after: Option<K>,
    /// At most so many.
    pub most: usize,
    /// The columns, as they show.
    pub columns: Vec<&'static str>,
}

/// The texts of chosen rows, in the order of the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Lines<K> {
    /// Each row with a text for each column.
    pub rows: Vec<Vec<SharedString>>,
    /// When there are more rows: up to this one the program has looked. The next question begins below it.
    pub more: Option<K>,
    /// Some of the chosen rows are no longer in the list: they were deleted, or a filter hides them.
    pub gone: bool,
}

/// Something that goes on in the background, and a word about it when it takes longer.
struct Work {
    shows: bool,
    _later: Task<()>,
}

impl Work {
    fn new<R: Rows>(of: fn(&mut Table<R>) -> Option<&mut Self>, cx: &mut Context<Table<R>>) -> Self {
        let later = cx.spawn(async move |table, cx| {
            cx.background_executor().timer(SOON).await;
            crate::if_there(table.update(cx, |table, cx| {
                if let Some(work) = of(table) {
                    work.shows = true;
                    cx.notify();
                }
            }));
        });
        Self {
            shows: false,
            _later: later,
        }
    }
}

/// On the way to a row that the program brings.
pub(super) struct Going<K> {
    to: To<K>,
    how: How,
    work: Work,
}

/// Rows that are copied page by page.
pub(super) struct Copying {
    count: usize,
    work: Work,
    _task: Task<()>,
}

/// What the line below the rows says, and what it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Said {
    Words(SharedString),
    /// Too many rows to copy: a file can hold them.
    TooMany(SharedString),
}

/// What a person copies.
enum Copied {
    Lines { rows: Vec<String>, gone: bool },
    TooMany,
    Failed(SharedString),
}

impl<R: Rows> Table<R> {
    /// What is chosen: all that the person clicked together, loaded or not.
    pub fn choice(&self) -> Choice<R::Key> {
        self.hand.choice(&|a, b| self.rows.order(a, b))
    }

    /// Whether a row is chosen.
    pub fn is_chosen(&self, key: &R::Key) -> bool {
        self.hand.has(key, &|a, b| self.rows.order(a, b))
    }

    /// Goes to a row, chooses it and shows it, whether it is loaded or not. When it isn't in this list, nothing is chosen, and the program says so
    /// in its own words.
    pub fn go(&mut self, to: To<R::Key>, cx: &mut Context<Self>) -> Found {
        self.way(to, How::Only, cx)
    }

    /// The row that [`Rows::go`] was asked for is here, at this place. When the person did something else meanwhile, nothing happens.
    pub fn arrive(&mut self, place: u64, cx: &mut Context<Self>) {
        let Some(going) = self.going.take() else { return };
        self.settle();
        let Some(last) = self.rows.count().checked_sub(1) else {
            return cx.notify();
        };
        let at = place.saturating_add_signed(going.to.by).min(last);
        if self.rows.key(at).is_some() {
            return self.reach(at, going.how, cx);
        }
        // The steps lead out of what came with it. What was asked for by its place and isn't there won't come.
        let to = To {
            from: Origin::Place(at),
            by: 0,
        };
        if going.to == to {
            self.said = Some(Said::Words(t("table-not-there")));
            cx.notify();
        } else {
            self.seek(to, going.how, cx);
        }
    }

    /// The row that [`Rows::go`] was asked for can't be had, and why. When the person did something else meanwhile, nothing happens.
    pub fn miss(&mut self, why: impl Into<SharedString>, cx: &mut Context<Self>) {
        if self.going.take().is_some() {
            self.said = Some(Said::Words(why.into()));
            cx.notify();
        }
    }

    /// The person does something else than wait for a row.
    pub(super) fn stop_going(&mut self, cx: &mut Context<Self>) {
        if self.going.take().is_some() {
            self.rows.stop(cx);
            cx.notify();
        }
    }

    /// Stops what goes on in the background: a way to a row, and copying. The answer is whether there was something to stop. A person does it with
    /// Escape or "Cancel", and a program before its rows become others, such as by a filter.
    pub fn stop(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.going.is_some() || self.copying.is_some();
        self.stop_going(cx);
        self.copying = None;
        if was {
            cx.notify();
        }
        was
    }

    /// A way that the person begins. When the row isn't in this list, they are told.
    pub(super) fn seek(&mut self, to: To<R::Key>, how: How, cx: &mut Context<Self>) {
        if self.way(to, how, cx) == Found::NotInList {
            self.said = Some(Said::Words(t("table-not-there")));
            cx.notify();
        }
    }

    /// Goes to a row and chooses it, as `how` says.
    fn way(&mut self, mut to: To<R::Key>, how: How, cx: &mut Context<Self>) -> Found {
        // Another step while the row isn't here yet goes on from there.
        if let (Some(going), Origin::Row(key)) = (&self.going, &to.from)
            && self.focused() == Some(key)
        {
            to = To {
                from: going.to.from.clone(),
                by: going.to.by.saturating_add(to.by),
            };
        }
        let last = self.rows.count().checked_sub(1);
        let begins = match &to.from {
            Origin::Start => Some(0),
            Origin::End => last,
            Origin::Place(place) => Some(*place),
            Origin::Row(key) => self.rows.place(key),
        };
        let at = begins.and_then(|from| Some((from.checked_add_signed(to.by), last?)));
        let here = match (&to.from, at) {
            // Only the program knows whether what is here ends where the list ends.
            (Origin::Start | Origin::End, _) => None,
            (_, Some((Some(at), last))) if at <= last && self.rows.key(at).is_some() => Some(at),
            _ => None,
        };
        if let Some(at) = here {
            self.stop_going(cx);
            self.reach(at, how, cx);
            return Found::Here;
        }
        if self.rows.go(&to, cx) {
            let before = self.going.take().map(|going| going.work);
            let work = before.unwrap_or_else(|| Work::new(|table| table.going.as_mut().map(|g| &mut g.work), cx));
            self.said = None;
            self.going = Some(Going { to, how, work });
            cx.notify();
            return Found::OnItsWay;
        }
        self.stop_going(cx);
        // What is here is all there is, so the way ends at its edge. Steps from a row that is gone begin at what is in view. Without steps it is
        // that row itself that is wanted, and no other one.
        let at = match begins {
            Some(begins) => Some(begins.saturating_add_signed(to.by)),
            None => (to.by != 0 || crate::table::planted("a_program_that_goes_to_a_row_hears_whether_it_is_there"))
                .then(|| self.scroll.visible().start),
        };
        let at = at.zip(last).map(|(at, last)| at.min(last));
        let Some(at) = at.filter(|at| self.rows.key(*at).is_some()) else {
            return Found::NotInList;
        };
        self.reach(at, how, cx);
        Found::Here
    }

    /// Chooses the row at a place, and shows it.
    fn reach(&mut self, place: u64, how: How, cx: &mut Context<Self>) {
        self.choose(place, how, cx);
        let near = self.scroll.visible();
        if place + 1 < near.start.saturating_sub(near.end - near.start) || place > near.end + (near.end - near.start) {
            self.scroll.centre(place);
        } else {
            self.scroll.reveal(place);
        }
        self.moved(cx);
    }

    /// Copies the chosen rows with the columns that are shown, a tab between two cells.
    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        let choice = self.choice();
        // Nobody sees the rows while they load or after a failure.
        if self.state != State::Ready || choice.is_empty() {
            return;
        }
        cx.stop_propagation();
        (self.said, self.copying) = (None, None);
        cx.notify();
        let (places, gone) = self.places(&choice);
        let count = places
            .iter()
            .map(|part| part.end.saturating_sub(part.start))
            .sum::<u64>()
            .saturating_sub(choice.without.iter().filter(|key| self.rows.place(key).is_some()).count() as u64);
        if count > COPY_MOST {
            return self.too_many(Some(count), cx);
        }
        let columns: Vec<_> = self.fitted().iter().map(|(i, _)| self.columns[*i].id).collect();
        if self.rows.whole() {
            let line = |place: u64| {
                let key = self.rows.key(place)?;
                let cells: Vec<_> = columns.iter().map(|id| self.text(place, id, cx)).collect();
                (!choice.without.contains(&key)).then(|| cells.join("\t"))
            };
            let rows = places.into_iter().flatten().filter_map(line).collect();
            return self.copied(Copied::Lines { rows, gone }, false, cx);
        }
        let task = cx.spawn(async move |table, cx| {
            let (mut rows, mut after, mut gone) = (Vec::new(), None, false);
            let end = loop {
                let ask = Ask {
                    choice: choice.clone(),
                    after: after.clone(),
                    most: COPY_AT_ONCE,
                    columns: columns.clone(),
                };
                let count = rows.len();
                let asked = table.update(cx, |table, cx| {
                    if let Some(copying) = &mut table.copying {
                        copying.count = count;
                    }
                    cx.notify();
                    table.rows.lines(ask, cx)
                });
                // The table is gone, and nobody waits for the rows.
                let Ok(asked) = asked else { return };
                let Some(asked) = asked else {
                    break Copied::Failed(t("table-copy-not-here"));
                };
                match asked.await {
                    Err(why) => break Copied::Failed(why),
                    Ok(lines) => {
                        let nothing = lines.rows.is_empty() && lines.more == after;
                        rows.extend(lines.rows.iter().map(|row| row.iter().map(one_line).collect::<Vec<_>>().join("\t")));
                        gone |= lines.gone;
                        if rows.len() as u64 > COPY_MOST {
                            break Copied::TooMany;
                        }
                        after = lines.more;
                        if after.is_none() {
                            break Copied::Lines { rows, gone };
                        }
                        if nothing {
                            break Copied::Failed(t("table-copy-not-here"));
                        }
                    }
                }
            };
            crate::if_there(table.update(cx, |table, cx| table.copied(end, true, cx)));
        });
        self.copying = Some(Copying {
            count: 0,
            work: Work::new(|table| table.copying.as_mut().map(|c| &mut c.work), cx),
            _task: task,
        });
    }

    /// The end of copying. Either all goes to the clipboard, or nothing.
    fn copied(&mut self, end: Copied, asked: bool, cx: &mut Context<Self>) {
        let waited = self.copying.take().is_some_and(|copying| copying.work.shows);
        match end {
            Copied::TooMany => self.too_many(None, cx),
            Copied::Failed(why) => self.said = Some(Said::Words(t("table-copy-failed").replace("{why}", &why).into())),
            // All was chosen, and each row taken out again.
            Copied::Lines { rows, gone: false } if rows.is_empty() => {}
            Copied::Lines { rows, .. } if rows.is_empty() => self.said = Some(Said::Words(t("table-copy-gone"))),
            Copied::Lines { rows, gone } => {
                cx.write_to_clipboard(ClipboardItem::new_string(rows.join("\n")));
                let text = if gone { t("table-copied-some") } else { t("table-copied") };
                // A person who waited hears that it is done.
                if gone || asked && waited {
                    let text = text.replace("{count}", &number(rows.len() as u64, cx));
                    self.said = Some(Said::Words(text.into()));
                }
            }
        }
        cx.notify();
    }

    fn too_many(&mut self, count: Option<u64>, cx: &mut Context<Self>) {
        let text = match count {
            Some(count) => t("table-too-many").replace("{count}", &number(count, cx)),
            None => t("table-more-than").to_string(),
        };
        self.said = Some(Said::TooMany(text.replace("{most}", &number(COPY_MOST, cx)).into()));
    }

    /// The places of the chosen rows in the order of the list, none twice, as far as they are known; and whether some aren't.
    fn places(&self, choice: &Choice<R::Key>) -> (Vec<Range<u64>>, bool) {
        let place = |key| self.rows.place(key);
        let mut parts: Vec<Range<u64>> = Vec::new();
        let mut gone = false;
        for part in &choice.parts {
            let range = match part {
                Part::All => Some(0..self.rows.count()),
                Part::Row(key) => place(key).map(|at| at..at + 1),
                Part::Between(a, b) => place(a).zip(place(b)).map(|(a, b)| a.min(b)..a.max(b) + 1),
            };
            gone |= range.is_none();
            parts.extend(range);
        }
        parts.sort_by_key(|range| range.start);
        let mut end = 0;
        for range in &mut parts {
            range.start = range.start.max(end);
            end = end.max(range.end);
        }
        (parts, gone)
    }

    /// The line below the rows.
    pub(super) fn draw_said(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<R>> {
        let cancel = |cx: &mut Context<Self>| {
            Button::new("table-cancel", Kind::Quiet, t("table-cancel")).on_click(cx.listener(|table, _, window, cx| {
                // The button goes, and the keys of the table act again.
                table.focus.focus(window, cx);
                table.stop(cx);
            }))
        };
        let (words, button) = if let Some(copying) = self.copying.as_ref().filter(|c| c.work.shows) {
            let words = t("table-copying").replace("{count}", &number(copying.count as u64, cx));
            (words.into(), Some(cancel(cx)))
        } else if self.going.as_ref().is_some_and(|going| going.work.shows) {
            (t("table-going"), Some(cancel(cx)))
        } else {
            match self.said.clone()? {
                Said::Words(words) => (words, None),
                Said::TooMany(words) => {
                    let save = Button::new("table-save", Kind::Quiet, t("table-save"));
                    let save = save.on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Save)));
                    (words, self.saves.then_some(save))
                }
            }
        };
        let theme = Theme::get(cx);
        Some(
            div()
                .debug_selector(|| "table-said".into())
                // A click on it is none on the row behind it.
                .occlude()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .flex()
                .items_center()
                .gap(theme.space.s2)
                .px(px(2.0 * super::PAD))
                .py(theme.space.s1)
                .bg(theme.colors.surface_3)
                .when(theme.look.contrast == Contrast::More, |d| {
                    d.border_t_1().border_color(theme.colors.border_strong)
                })
                .text_size(theme.text.label.size)
                .line_height(theme.text.label.line)
                .text_color(theme.colors.text)
                .child(div().min_w(px(0.0)).child(words))
                .children(button),
        )
    }
}

fn number(n: u64, cx: &App) -> String {
    Region::get(cx).number(n as f64, 0)
}

/// The text of a cell on one line: a line break or a tab in it would tear the row, on the screen and in what is copied.
pub(super) fn one_line(text: &SharedString) -> SharedString {
    if text.contains(char::is_control) {
        text.replace(char::is_control, " ").into()
    } else {
        text.clone()
    }
}
