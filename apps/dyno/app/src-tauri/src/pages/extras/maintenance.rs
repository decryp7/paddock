//! When Dyno's own heavier work may run.

use crate::commands::Commands;
use crate::data::{self, Asked, Came, Counts, From, How, Question};
use crate::dto::{CommandError, ErrorCode};
use crate::pages::lines::answered;
use crate::pages::parts::{card, column, note, row, said, text, Tone};
use crate::pages::trouble;
use crate::pages::words::moment;
use dyno_core::extras::maintenance::{MaintenanceSettings, MaintenanceStatus, Weekday, Window as Hours, MAX_WINDOWS};
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::component::input::{InputEvent, InputState};
use gpui::component::scroll::ScrollableElement;
use gpui::component::switch::Switch;
use gpui::field::Field;
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use std::time::Duration;

const DAYS: [(Weekday, &str); 7] = [
    (Weekday::Mon, "Mon"),
    (Weekday::Tue, "Tue"),
    (Weekday::Wed, "Wed"),
    (Weekday::Thu, "Thu"),
    (Weekday::Fri, "Fri"),
    (Weekday::Sat, "Sat"),
    (Weekday::Sun, "Sun"),
];

const ABOUT: &str =
    "Limit Dyno's own heavier background work to the hours you choose. It never limits anything you click: a scan or a report \
                     you ask for always runs at once. Nothing else on your computer is affected.";

/// A window while it is edited: the times are what stands in the fields.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Edited {
    days: Vec<Weekday>,
    from: String,
    to: String,
}

/// What the person has made of the windows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Draft {
    enabled: bool,
    windows: Vec<Edited>,
}

impl Draft {
    fn of(settings: &MaintenanceSettings) -> Self {
        let window = |hours: &Hours| Edited {
            days: hours.days.clone(),
            from: clock(hours.start_minute),
            to: clock(hours.end_minute),
        };
        Self {
            enabled: settings.enabled,
            windows: settings.windows.iter().map(window).collect(),
        }
    }

    /// The windows on or off. The first one comes by itself, so that there is something to change.
    fn turn(&mut self, on: bool) {
        self.enabled = on;
        if on && self.windows.is_empty() {
            self.add();
        }
    }

    /// One more: the nights of the working week.
    fn add(&mut self) {
        if self.windows.len() < MAX_WINDOWS {
            self.windows.push(Edited {
                days: DAYS[..5].iter().map(|(day, _)| *day).collect(),
                from: clock(22 * 60),
                to: clock(2 * 60),
            });
        }
    }

    /// Without this window. A second click can come before the first one is drawn.
    fn remove(&mut self, window: usize) {
        if window < self.windows.len() {
            self.windows.remove(window);
        }
    }

    fn turn_day(&mut self, window: usize, day: Weekday) {
        if let Some(window) = self.windows.get_mut(window) {
            let days = DAYS.iter().map(|(d, _)| *d);
            window.days = days.filter(|d| window.days.contains(d) != (*d == day)).collect();
        }
    }

    /// The settings to save, or what is wrong.
    fn settings(&self) -> Result<MaintenanceSettings, String> {
        let minute = |text: &str| minute(text).ok_or_else(|| "Write each time as hours and minutes, such as 22:00.".to_string());
        let hours = |w: &Edited| -> Result<Hours, String> {
            Ok(Hours {
                days: w.days.clone(),
                start_minute: minute(&w.from)?,
                end_minute: minute(&w.to)?,
            })
        };
        let settings = MaintenanceSettings {
            enabled: self.enabled,
            windows: self.windows.iter().map(hours).collect::<Result<_, _>>()?,
        };
        settings.validate()?;
        Ok(settings)
    }
}

/// 1320 as "22:00".
fn clock(minute: u16) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// "22:00" as 1320.
fn minute(text: &str) -> Option<u16> {
    let (hour, minute) = text.trim().split_once(':')?;
    let number = |text: &str, digits: std::ops::RangeInclusive<usize>| {
        let good = digits.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
        // conformance: dropped-error — it is no time, and the page says so
        good.then(|| text.parse::<u16>().ok()).flatten()
    };
    let (hour, minute) = (number(hour, 1..=2)?, number(minute, 2..=2)?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// "Mon to Fri", "Sat, Sun", "Every day".
fn days(days: &[Weekday]) -> String {
    let mut runs: Vec<Vec<&str>> = vec![Vec::new()];
    for (day, name) in DAYS {
        let last = runs.len() - 1;
        if days.contains(&day) {
            runs[last].push(name);
        } else if !runs[last].is_empty() {
            runs.push(Vec::new());
        }
    }
    let words: Vec<String> = runs
        .iter()
        .filter_map(|run| match run.as_slice() {
            [] => None,
            all if all.len() == DAYS.len() => Some("Every day".into()),
            [first, _, .., last] => Some(format!("{first} to {last}")),
            few => Some(few.join(", ")),
        })
        .collect();
    words.join(", ")
}

/// "Mon to Fri, 22:00 to 02:00 the next day".
fn summary(hours: &Hours) -> String {
    let next = if hours.end_minute <= hours.start_minute {
        " the next day"
    } else {
        ""
    };
    format!(
        "{}, {} to {}{next}",
        days(&hours.days),
        clock(hours.start_minute),
        clock(hours.end_minute)
    )
}

/// Whether heavier work can run now, and until when.
fn says(status: &MaintenanceStatus, now: Timestamp, zone: &TimeZone, region: &Region) -> (Tone, String) {
    let at = |at| moment(at, now, zone, region);
    match status {
        MaintenanceStatus { enabled: false, .. } => (Tone::Good, "Not limited: heavier background work can run at any time.".into()),
        MaintenanceStatus {
            open_now: true,
            closes_at: Some(closes),
            ..
        } => (Tone::Good, format!("Open until {}.", at(*closes))),
        MaintenanceStatus { open_now: true, .. } => (Tone::Good, "Open.".into()),
        MaintenanceStatus {
            next_opens_at: Some(opens),
            ..
        } => (Tone::Info, format!("Closed. The next window opens {}.", at(*opens))),
        _ => (Tone::Info, "Closed. No window opens in the coming week.".into()),
    }
}

/// So often both are asked for: a window opens and closes without a word, and somebody else can change them.
pub(super) const EACH: Duration = Duration::from_secs(60);

/// The windows that are set.
#[derive(Debug, Clone, PartialEq)]
struct Windows;

impl Question for Windows {
    type Answer = MaintenanceSettings;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<MaintenanceSettings> {
        How::Ask(Request::Settings, |reply| match reply {
            Reply::Settings(settings) => Some(settings.maintenance),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the windows".into()
    }

    fn from(_: &MaintenanceSettings) -> From {
        From::Asked
    }
}

/// Whether heavier work can run.
#[derive(Debug, Clone, PartialEq)]
struct IsOpen;

impl Question for IsOpen {
    type Answer = MaintenanceStatus;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<MaintenanceStatus> {
        How::Ask(Request::Maintenance, |reply| match reply {
            Reply::Maintenance(status) => Some(status),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the windows".into()
    }

    fn from(_: &MaintenanceStatus) -> From {
        From::Asked
    }
}

/// The two fields of a window.
struct Fields {
    from: Entity<InputState>,
    to: Entity<InputState>,
    _hears: [Subscription; 2],
}

/// The tab.
pub(super) struct Maintenance {
    settings: Entity<Asked<Windows>>,
    status: Entity<Asked<IsOpen>>,
    /// The windows that the draft began with. They can change in another window meanwhile.
    began_with: Option<MaintenanceSettings>,
    draft: Draft,
    fields: Vec<Fields>,
    saving: bool,
    refused: Option<String>,
    /// Somebody else changed the windows while the person was editing them.
    elsewhere: bool,
    _asks: Task<()>,
    _hears: [Subscription; 3],
}

fn settings(commands: &Commands) -> Result<Box<dyno_core::settings::Settings>, CommandError> {
    match commands.ask(Request::Settings)? {
        Reply::Settings(settings) => Ok(settings),
        _ => Err(other_kind()),
    }
}

fn other_kind() -> CommandError {
    CommandError::internal("The agent gave an answer of another kind. Restart Dyno, and if it stays, reinstall it.")
}

/// Saves the windows into the settings as they are now, so that nothing else in them changes. Windows that are not those that the
/// person has seen stay as they are (ADR 0034, decision 5).
fn save(commands: &Commands, seen: &MaintenanceSettings, windows: MaintenanceSettings) -> Result<(), CommandError> {
    let mut settings = settings(commands)?;
    if settings.maintenance != *seen {
        return Err(CommandError::new(
            ErrorCode::Stale,
            "The windows were not saved, because they were changed elsewhere.",
        ));
    }
    let base_revision = Some(settings.revision);
    settings.maintenance = windows;
    commands.ask(Request::SaveSettings { settings, base_revision }).map(drop)
}

/// Why the windows were not saved. When they were changed elsewhere, the note above says what to do: "Try again" would take back what
/// somebody else did (407).
fn refusal(e: &CommandError) -> String {
    match e.code {
        ErrorCode::Stale => e.message.clone(),
        _ => trouble::said(e),
    }
}

impl Maintenance {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (settings, status) = (cx.new(Asked::<Windows>::new), cx.new(Asked::<IsOpen>::new));
        settings.update(cx, |asked, cx| asked.ask(Windows, cx));
        status.update(cx, |asked, cx| asked.ask(IsOpen, cx));
        let asks = cx.spawn(async move |tab, cx| loop {
            cx.background_executor().timer(EACH).await;
            if tab.update(cx, |tab: &mut Self, cx| tab.asks_quietly(cx)).is_err() {
                // The page is closed.
                return;
            }
        });
        Self {
            _hears: [
                cx.subscribe_in(&settings, window, |tab, _, _: &Came, window, cx| tab.sees(window, cx)),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&status, |_, _, cx| cx.notify()),
            ],
            _asks: asks,
            settings,
            status,
            began_with: None,
            draft: Draft::default(),
            fields: Vec::new(),
            saving: false,
            refused: None,
            elsewhere: false,
        }
    }

    fn asks_quietly(&self, cx: &mut Context<Self>) {
        self.settings.update(cx, |asked, cx| asked.again_quietly(cx));
        self.status.update(cx, |asked, cx| asked.again_quietly(cx));
    }

    /// Other windows came. What the person is editing stays, and the page says so.
    fn sees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let known = answered(&self.settings, cx);
        if known == self.began_with.as_ref() {
            return;
        }
        let known = known.cloned();
        let edits = self.began_with.as_ref().is_some_and(|b| self.draft != Draft::of(b));
        let saved = self.draft.settings().ok() == known;
        self.began_with = known;
        if edits && !saved {
            self.elsewhere = true;
            cx.notify();
        } else {
            self.discards(window, cx);
        }
    }

    /// Back to the windows that the agent has.
    fn discards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.elsewhere = false;
        let draft = self.began_with.as_ref().map(Draft::of).unwrap_or_default();
        self.edits(|now| *now = draft, window, cx);
    }

    /// Changes the windows, and makes the fields for them.
    fn edits(&mut self, change: impl FnOnce(&mut Draft), window: &mut Window, cx: &mut Context<Self>) {
        change(&mut self.draft);
        self.refused = None;
        self.fields.truncate(self.draft.windows.len());
        for (i, edited) in self.draft.windows.iter().enumerate() {
            match self.fields.get(i) {
                Some(fields) => {
                    for (field, text) in [(&fields.from, &edited.from), (&fields.to, &edited.to)] {
                        if field.read(cx).value() != text.as_str() {
                            field.update(cx, |field, cx| field.set_value(text.clone(), window, cx));
                        }
                    }
                }
                None => {
                    let mut field = |text: &String, to: fn(&mut Edited) -> &mut String| {
                        let field = cx.new(|cx| {
                            let mut field = InputState::new(window, cx);
                            field.set_value(text.clone(), window, cx);
                            field
                        });
                        let hears = cx.subscribe(&field, move |tab: &mut Self, field, event: &InputEvent, cx| {
                            if matches!(event, InputEvent::Change) {
                                if let Some(edited) = tab.draft.windows.get_mut(i) {
                                    *to(edited) = field.read(cx).value().to_string();
                                    tab.refused = None;
                                    cx.notify();
                                }
                            }
                        });
                        (field, hears)
                    };
                    let (from, hears_from) = field(&edited.from, |e| &mut e.from);
                    let (to, hears_to) = field(&edited.to, |e| &mut e.to);
                    self.fields.push(Fields {
                        from,
                        to,
                        _hears: [hears_from, hears_to],
                    });
                }
            }
        }
        cx.notify();
    }

    fn saves(&mut self, cx: &mut Context<Self>) {
        let (Ok(windows), Some(seen)) = (self.draft.settings(), self.began_with.clone()) else {
            return;
        };
        let saves = data::command(cx, move |commands| save(commands, &seen, windows));
        (self.saving, self.refused, self.elsewhere) = (true, None, false);
        cx.spawn(async move |tab, cx| {
            let answer = saves.await;
            // conformance: dropped-error — the person left the page; the agent has the windows or has refused them
            let _ = tab.update(cx, |tab, cx| {
                tab.saving = false;
                tab.refused = answer.problem().map(refusal);
                tab.asks_quietly(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn window(&self, i: usize, edited: &Edited, fields: &Fields, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let days = DAYS.map(|(day, name)| {
            Button::new((name, i), Kind::Ordinary, name)
                .chosen(edited.days.contains(&day))
                .on_click(cx.listener(move |tab, _, window, cx| tab.edits(|draft| draft.turn_day(i, day), window, cx)))
        });
        let time = |id: &str, label, field: &Entity<InputState>, text: &str| {
            let wrong = minute(text).is_none().then_some("Such as 22:00");
            div()
                .w(px(130.0))
                .child(Field::text(format!("{id}-{i}"), label, field, cx).wrong(wrong))
        };
        let words = match (minute(&edited.from), minute(&edited.to)) {
            (Some(start_minute), Some(end_minute)) if !edited.days.is_empty() => summary(&Hours {
                days: edited.days.clone(),
                start_minute,
                end_minute,
            }),
            _ => String::new(),
        };
        let remove = Button::new(("remove-window", i), Kind::Quiet, "Remove window").on_click(cx.listener(move |tab, _, window, cx| {
            tab.edits(|draft| draft.remove(i), window, cx);
        }));
        card(cx)
            .opacity(if self.draft.enabled { 1.0 } else { 0.6 })
            .child(row(t.space.s1).flex_wrap().children(days))
            .child(
                row(t.space.s3)
                    .flex_wrap()
                    .items_start()
                    .child(time("from", "From", &fields.from, &edited.from))
                    .child(time("to", "To", &fields.to, &edited.to)),
            )
            .child(
                row(t.space.s3)
                    .child(said(t.text.body, words).flex_1().min_w(px(0.0)).text_color(t.colors.text_muted))
                    .child(remove),
            )
            .into_any_element()
    }

    fn form(&self, settings: &MaintenanceSettings, status: &MaintenanceStatus, cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let draft = &self.draft;
        let (tone, words) = says(status, data::standing(cx).time(), &TimeZone::system(), Region::get(cx));
        let label = "Only run heavier work in these windows";
        let switch = Switch::new("only-in-windows")
            .checked(draft.enabled)
            .accessibility_label(label)
            .on_change(cx.listener(|tab, on: &bool, window, cx| {
                let on = *on;
                tab.edits(|draft| draft.turn(on), window, cx);
            }));
        let windows = draft.windows.iter().zip(&self.fields).enumerate();
        let windows = windows.map(|(i, (edited, fields))| self.window(i, edited, fields, cx));
        let full = draft.windows.len() >= MAX_WINDOWS;
        let add = (draft.enabled || !draft.windows.is_empty()).then(|| {
            let add = Button::new("add-window", Kind::Ordinary, "Add window")
                .off(full)
                .on_click(cx.listener(|tab, _, window, cx| tab.edits(Draft::add, window, cx)));
            let most = full.then(|| said(t.text.body, format!("At most {MAX_WINDOWS} windows.")).text_color(t.colors.text_muted));
            row(t.space.s3).child(add).children(most)
        });
        let (changed, wanted) = (*draft != Draft::of(settings), draft.settings());
        let wrong = wanted.as_ref().err().or(self.refused.as_ref());
        let discard = Button::new("discard", Kind::Ordinary, "Discard changes")
            .off(!changed || self.saving)
            .on_click(cx.listener(|tab, _, window, cx| tab.discards(window, cx)));
        let save = if self.saving { "Saving…" } else { "Save windows" };
        let save = Button::new("save-windows", Kind::Main, save)
            .off(!changed || wanted.is_err() || self.saving)
            .on_click(cx.listener(|tab, _, _, cx| tab.saves(cx)));
        let inside = column(t.space.s3)
            .max_w(px(760.0))
            .child(said(t.text.body, ABOUT).text_color(t.colors.text_muted))
            .child(note("windows-now", tone, words, cx))
            .child(
                row(t.space.s3)
                    .child(
                        column(px(0.0))
                            .flex_1()
                            .child(text(t.text.body).font_weight(FontWeight::MEDIUM).child(label))
                            .child(said(t.text.label, "Off means any time.").text_color(t.colors.text_muted)),
                    )
                    .child(switch),
            )
            .children(windows)
            .children(add)
            .children(self.elsewhere.then(|| {
                let theirs = settings.windows.iter().map(summary).collect::<Vec<_>>().join("; ");
                let theirs = match (settings.enabled, theirs.as_str()) {
                    (false, _) => "There heavier work is not limited any more.".into(),
                    (true, windows) => format!("There they became: {windows}."),
                };
                let words = format!(
                    "The windows were changed elsewhere while you edited them. {theirs} \"Discard changes\" takes these, \"Save windows\" \
                     puts yours in their place."
                );
                note("changed-elsewhere", Tone::Warning, words, cx)
            }))
            .children(wrong.map(|why| note("windows-wrong", Tone::Danger, why.clone(), cx)))
            .child(row(t.space.s2).child(discard).child(save));
        div().size_full().overflow_y_scrollbar().child(inside).into_any_element()
    }
}

impl Render for Maintenance {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let both = data::all((self.settings.read(cx), self.status.read(cx)));
        let form = both.draw("maintenance", |(settings, status)| self.form(settings, status, cx), cx);
        div().size_full().flex().flex_col().child(form)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{british, plain};
    use super::*;
    use dyno_core::time::{DAY, HOUR};
    use Weekday::*;

    fn hours(days: &[Weekday], start_minute: u16, end_minute: u16) -> Hours {
        Hours {
            days: days.into(),
            start_minute,
            end_minute,
        }
    }

    /// The note above says what to do, and "Try again" would take back what somebody else did (407).
    #[test]
    fn a_refusal_over_a_change_of_somebody_else_does_not_say_to_try_again() {
        let words = "The windows were not saved, because they were changed elsewhere.";
        assert_eq!(refusal(&CommandError::new(ErrorCode::Stale, words)), words);
        let slow = refusal(&CommandError::new(ErrorCode::Timeout, "The agent did not answer."));
        assert_eq!(slow, "The agent did not answer. It took too long. Try again.");
    }

    #[test]
    fn times_are_read_and_written_as_a_clock_shows_them() {
        let good = [("22:00", 1320), ("2:05", 125), (" 00:00 ", 0), ("23:59", 1439)];
        for (text, wanted) in good {
            assert_eq!(minute(text), Some(wanted), "{text:?}");
        }
        for text in ["", "22", "24:00", "12:60", "1:5", "+1:00", "12:00:00", "１２:00", "123:00"] {
            assert_eq!(minute(text), None, "{text:?}");
        }
        assert_eq!([0, 125, 1320, 1439].map(clock), ["00:00", "02:05", "22:00", "23:59"]);
    }

    #[test]
    fn days_that_follow_each_other_are_one_word() {
        for (these, wanted) in [
            (&[][..], ""),
            (&[Mon, Tue, Wed, Thu, Fri], "Mon to Fri"),
            (&[Sat, Sun], "Sat, Sun"),
            (&[Mon, Wed, Thu, Fri, Sun], "Mon, Wed to Fri, Sun"),
            (&[Mon, Tue, Wed, Thu, Fri, Sat, Sun], "Every day"),
        ] {
            assert_eq!(days(these), wanted);
        }
        assert_eq!(summary(&hours(&[Sat], 600, 720)), "Sat, 10:00 to 12:00");
        assert_eq!(summary(&hours(&[Sat], 1320, 120)), "Sat, 22:00 to 02:00 the next day");
    }

    #[test]
    fn a_draft_is_changed_and_checked_before_it_is_saved() {
        let mut draft = Draft::of(&MaintenanceSettings::default());
        assert_eq!(draft.settings(), Ok(MaintenanceSettings::default()));
        draft.turn(true);
        let nights = MaintenanceSettings {
            enabled: true,
            windows: vec![hours(&[Mon, Tue, Wed, Thu, Fri], 1320, 120)],
        };
        assert_eq!(draft.settings(), Ok(nights.clone()));
        assert_eq!(Draft::of(&nights), draft, "what was saved is shown again as it was");
        draft.turn(false);
        draft.turn(true);
        assert_eq!(draft.windows.len(), 1, "only the first comes by itself");

        draft.turn_day(0, Wed);
        draft.turn_day(0, Sun);
        draft.turn_day(7, Sun);
        assert_eq!(draft.windows[0].days, [Mon, Tue, Thu, Fri, Sun]);
        draft.turn_day(0, Wed);
        assert_eq!(draft.windows[0].days, [Mon, Tue, Wed, Thu, Fri, Sun], "in the order of the week");

        draft.windows[0].to = "2 o'clock".into();
        assert_eq!(draft.settings(), Err("Write each time as hours and minutes, such as 22:00.".into()));
        draft.windows[0].to = "22:00".into();
        assert_eq!(
            draft.settings(),
            Err("A window must end at a different time than it starts.".into())
        );
        draft.windows.clear();
        assert_eq!(draft.settings(), Err("Add a window, or turn maintenance windows off.".into()));
        for _ in 0..20 {
            draft.add();
        }
        assert_eq!(draft.windows.len(), MAX_WINDOWS);
    }

    #[test]
    fn the_status_says_until_when() {
        let now = Timestamp(10 * DAY + 12 * HOUR);
        let says = |enabled, open_now, closes: Option<i64>, opens: Option<i64>| {
            let status = MaintenanceStatus {
                enabled,
                open_now,
                closes_at: closes.map(|h| now.plus(h * HOUR)),
                next_opens_at: opens.map(|h| now.plus(h * HOUR)),
            };
            plain(&super::says(&status, now, &TimeZone::UTC, &british()).1)
        };
        assert_eq!(
            says(false, true, None, None),
            "Not limited: heavier background work can run at any time."
        );
        assert_eq!(says(true, true, None, None), "Open.");
        assert_eq!(says(true, true, Some(2), None), "Open until 14:00.");
        assert_eq!(
            says(true, false, None, Some(24)),
            "Closed. The next window opens 12 Jan 1970, 12:00."
        );
        assert_eq!(says(true, false, None, None), "Closed. No window opens in the coming week.");
    }

    #[test]
    fn a_window_is_removed_once_however_often_the_person_clicks() {
        let mut draft = Draft::default();
        draft.add();
        draft.remove(0);
        draft.remove(0);
        draft.turn_day(7, Weekday::Sun);
        assert!(draft.windows.is_empty());
    }
}
