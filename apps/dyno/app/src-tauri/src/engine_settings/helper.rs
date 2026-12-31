//! "Administrator readings" in the settings: whether Dyno's helper is on, what it adds, and turning it on, repairing, updating and turning
//! it off.

use super::doing::{kept, Doing, Over};
use crate::data::{all, Asked, Came, Counts, From, How, Question};
use crate::pages::parts::{badge, column, note, row, said, text, Tone};
use crate::pages::words::moment;
use dyno_core::helper_wire::{AuditEntry, AuditVerdict, HelperAction, HelperState, HelperStatus};
use dyno_core::jobs::JobSpec;
use dyno_core::protocol::{Reply, Request};
use dyno_core::time::Timestamp;
use gpui::button::{Button, Kind};
use gpui::number::Region;
use gpui::theme::Theme;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, EventEmitter, FontWeight, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Window,
};
use jiff::tz::TimeZone;
use paddock_desktop::settings::{self, Part};
use std::time::{Duration, Instant};

/// The section's id. The pages lead here from a reading that needs the helper.
pub(super) const SECTION: &str = "helper";

/// So often it is asked how the helper stands while the settings are open: the system's settings can switch it off too.
const EACH: Duration = Duration::from_secs(60);
/// So long a helper may take to start. After that the person can repair it.
const STARTS_WITHIN: Duration = Duration::from_secs(180);

const READS_ONLY: &str = "It reads system details that need administrator rights. It installs or removes only itself. On Windows it also \
     installs the disk-health tool when you ask; on macOS, and on Linux with the .deb package, it also sets Dyno's own scheduled wakes.";
const CANCEL: &str = "Cancel works until the system asks for your permission. If you choose Cancel or No there instead, nothing is \
     installed or changed.";
const STILL_STARTING: &str = "It is still starting, which takes longer than usual. Check again, or repair the helper.";

/// How the helper stands. It is asked now, so the agent asks the helper.
#[derive(Debug, Clone, PartialEq)]
struct Now;

impl Question for Now {
    type Answer = HelperStatus;
    const COUNTS: Counts = Counts::each(EACH);

    fn how(&self) -> How<HelperStatus> {
        How::Ask(Request::HelperStatus, |reply| match reply {
            Reply::HelperStatus(status) => Some(*status),
            _ => None,
        })
    }

    fn words(&self, _: &Region) -> String {
        "the helper".into()
    }

    fn from(_: &HelperStatus) -> From {
        From::Asked
    }
}

/// A state in words, and what can be done in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Face {
    label: &'static str,
    tone: Tone,
    /// The one main action.
    act: Option<HelperAction>,
    turns_off: bool,
}

/// `is_late`: it has been starting for longer than it may.
fn face(state: HelperState, is_late: bool) -> Face {
    use HelperAction::{Repair, TurnOn, Update};
    let (label, tone, act, turns_off) = match state {
        HelperState::NotIncluded => ("Not available here", Tone::Info, None, false),
        HelperState::Off => ("Off", Tone::Info, Some(TurnOn), false),
        HelperState::NotRunning => ("Not running", Tone::Warning, Some(Repair), true),
        HelperState::Starting if is_late => ("Starting", Tone::Warning, Some(Repair), true),
        HelperState::Starting => ("Starting", Tone::Info, None, false),
        HelperState::Missing => ("Needs repair", Tone::Warning, Some(Repair), true),
        HelperState::Foreign => ("Not trusted", Tone::Warning, Some(Repair), true),
        HelperState::Outdated => ("Too old for this Dyno", Tone::Warning, Some(Update), true),
        HelperState::UpdateAvailable => ("On, update available", Tone::Good, Some(Update), true),
        HelperState::Ready => ("On", Tone::Good, None, true),
    };
    Face {
        label,
        tone,
        act,
        turns_off,
    }
}

const fn verb(action: HelperAction) -> &'static str {
    match action {
        HelperAction::TurnOn => "Turn on administrator readings",
        HelperAction::Repair => "Repair the helper",
        HelperAction::Update => "Update the helper",
        HelperAction::TurnOff => "Turn off administrator readings",
    }
}

const fn does(action: HelperAction) -> &'static str {
    match action {
        HelperAction::TurnOn => "Dyno asks the system for permission, then starts the helper.",
        HelperAction::Repair => "Dyno asks the system for permission, then installs the helper again.",
        HelperAction::Update => "Dyno asks the system for permission, then installs the newer helper.",
        HelperAction::TurnOff => "Dyno removes the helper from this computer.",
    }
}

/// The word beside the title while it does this.
const fn doing_it(action: HelperAction) -> &'static str {
    match action {
        HelperAction::TurnOn => "Turning on",
        HelperAction::Repair => "Repairing",
        HelperAction::Update => "Updating",
        HelperAction::TurnOff => "Turning off",
    }
}

/// How long until it is asked again. `waited`: it has been on its way for so long. `None`: it isn't.
fn pause(waited: Option<Duration>) -> Duration {
    let Some(waited) = waited else { return EACH };
    match waited.as_secs() {
        0..2 => Duration::from_secs(2),
        2..6 => Duration::from_secs(4),
        6..14 => Duration::from_secs(8),
        14..180 => Duration::from_secs(15),
        _ => EACH,
    }
}

/// What is known of the helper and what is done with it, for every window.
pub(super) struct Helper {
    asked: Entity<Asked<Now>>,
    pub(super) doing: Entity<Doing>,
    /// The state in which it is on its way, and since when. It stays while nobody knows, and when the settings are closed.
    starts: Option<(HelperState, Instant)>,
    _hears: [Subscription; 2],
}

/// After it took in what came.
impl EventEmitter<Came> for Helper {}

impl Helper {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let asked = cx.new(Asked::new);
        let doing = cx.new(|_| Doing::default());
        let ends = cx.subscribe(&doing, |this: &mut Self, _, over: &Over, cx| {
            if over.done {
                // Another helper is on its way now.
                this.starts = None;
            }
            // However it ended, what is shown is how it is, and no guess.
            this.asked.update(cx, |asked, cx| asked.ask(Now, cx));
        });
        let came = cx.subscribe(&asked, |this: &mut Self, _, came: &Came, cx| {
            this.starts = match (this.state(cx), this.starts) {
                (None, starts) => starts,
                (Some(state), Some(starts)) if starts.0 == state => Some(starts),
                (Some(state @ (HelperState::NotRunning | HelperState::Starting)), _) => Some((state, cx.background_executor().now())),
                (Some(_), _) => None,
            };
            cx.emit(*came);
            cx.notify();
        });
        Self {
            asked,
            doing,
            starts: None,
            _hears: [ends, came],
        }
    }

    fn state(&self, cx: &App) -> Option<HelperState> {
        self.asked.read(cx).current(cx).ok().map(|status| status.state)
    }

    /// For how long it has been on its way in the same state.
    fn waited(&self, cx: &App) -> Option<Duration> {
        let (_, since) = self.starts?;
        Some(cx.background_executor().now().saturating_duration_since(since))
    }
}

/// Asks how the helper stands, as long as a page has it: at once, and then again and again.
pub(super) struct Looks {
    helper: Entity<Helper>,
    next: Option<Task<()>>,
    _hears: Subscription,
}

impl Looks {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let helper = kept(Helper::new, cx);
        let hears = cx.subscribe(&helper, |looks: &mut Self, _, _: &Came, cx| looks.looks_later(cx));
        helper.read(cx).asked.clone().update(cx, |asked, cx| asked.ask(Now, cx));
        let mut looks = Self {
            helper,
            next: None,
            _hears: hears,
        };
        looks.looks_later(cx);
        looks
    }

    /// Asks again after a while: soon while the helper is on its way, else now and then.
    fn looks_later(&mut self, cx: &mut Context<Self>) {
        let pause = pause(self.helper.read(cx).waited(cx));
        self.next = Some(cx.spawn(async move |looks, cx| {
            cx.background_executor().timer(pause).await;
            // conformance: dropped-error — the settings are closed
            let _ = looks.update(cx, |looks, cx| {
                let asked = looks.helper.read(cx).asked.clone();
                asked.update(cx, |asked, cx| asked.again_quietly(cx));
            });
        }));
    }
}

struct Page {
    helper: Entity<Helper>,
    details: bool,
    past: bool,
    _looks: Entity<Looks>,
    _hears: [Subscription; 2],
}

/// Puts the part into its section, which the settings must have.
pub(super) fn start(cx: &mut App) {
    settings::add_part(
        SECTION,
        "administrator readings, helper, permission, service, turn on, repair, update, turn off",
        cx,
        |_, cx| cx.new(Page::new),
    );
}

impl Part for Page {}

impl Page {
    fn new(cx: &mut Context<Self>) -> Self {
        let helper = kept(Helper::new, cx);
        let (asked, doing) = (helper.read(cx).asked.clone(), helper.read(cx).doing.clone());
        let hears = [
            cx.observe(&asked, |_, _, cx| cx.notify()),
            cx.observe(&doing, |_, _, cx| cx.notify()),
        ];
        Self {
            helper,
            details: false,
            past: false,
            _looks: cx.new(Looks::new),
            _hears: hears,
        }
    }

    fn asks(&mut self, cx: &mut Context<Self>) {
        let asked = self.helper.read(cx).asked.clone();
        asked.update(cx, |asked, cx| asked.ask(Now, cx));
    }

    fn acts(&self, action: HelperAction, kind: Kind, cx: &App) -> Button {
        let doing = self.helper.read(cx).doing.clone();
        Button::new(verb(action), kind, verb(action)).on_click(move |_, _, cx| {
            doing.update(cx, |doing, cx| doing.begins(JobSpec::Helper { action }, does(action), cx));
        })
    }

    fn known(&self, status: &HelperStatus, cx: &Context<Self>) -> Div {
        let t = Theme::get(cx);
        let quiet = |words: String| said(t.text.body, words).text_color(t.colors.text_muted);
        let helper = self.helper.read(cx);
        let is_late = status.state == HelperState::Starting && helper.waited(cx).is_some_and(|waited| waited > STARTS_WITHIN);
        let face = face(status.state, is_late);
        let doing = helper.doing.read(cx);
        if let Some(spec) = doing.at_work() {
            // What was read before it began is no longer so.
            let label = match spec {
                JobSpec::Helper { action } => doing_it(*action),
                _ => face.label,
            };
            return column(t.space.s3)
                .child(row(t.space.s2).child(badge(label, Tone::Info, cx)))
                .children(doing.draw("helper-ended", Some(CANCEL), cx));
        }
        let version = status.version.as_ref().map(|v| quiet(format!("Version {v}")));
        let top = row(t.space.s2).child(badge(face.label, face.tone, cx)).children(version);
        let page = column(t.space.s3).child(top).child(said(t.text.body, status.message.clone()));
        let error = status.error.clone().map(|why| note("helper-error", Tone::Danger, why, cx));
        let ended = doing.draw("helper-ended", None, cx);
        // Both say why the last one did not work, and one is enough.
        let error = error.filter(|_| ended.is_none());
        let late = is_late.then(|| note("helper-late", Tone::Info, STILL_STARTING, cx));
        let adds = match status.state {
            HelperState::Off => Some("Turning it on adds:"),
            state if state.usable() => Some("Dyno also shows:"),
            _ => None,
        };
        let adds = adds.filter(|_| !status.readings.is_empty()).map(|title| {
            let line = |words: &String| said(t.text.body, format!("•  {words}"));
            column(t.space.s1)
                .child(said(t.text.body, title).font_weight(FontWeight::MEDIUM))
                .children(status.readings.iter().map(line))
                .child(quiet(READS_ONLY.into()).pt(t.space.s1))
        });
        let prompt = face.act.map(|_| quiet(format!("{} Each change asks once.", status.prompt)));
        let again = cx.listener(|page, _, _, cx| page.asks(cx));
        let can_look = status.state != HelperState::NotIncluded;
        let buttons = row(t.space.s2)
            .flex_wrap()
            .children(face.act.map(|action| self.acts(action, Kind::Main, cx)))
            .children(face.turns_off.then(|| self.acts(HelperAction::TurnOff, Kind::Ordinary, cx)))
            .children(can_look.then(|| Button::new("helper-again", Kind::Ordinary, "Check again").on_click(again)));
        page.children(error)
            .children(ended)
            .children(late)
            .children(adds)
            .children(prompt)
            .child(buttons)
            .children(self.past(&status.recent, cx))
            .children(self.details(status.detail.as_ref(), cx))
    }

    /// What the helper did last, folded in.
    fn past(&self, all: &[AuditEntry], cx: &Context<Self>) -> Option<Div> {
        let (first, t) = (all.first(), Theme::get(cx));
        first?;
        let turn = cx.listener(|page, _, _, cx| {
            page.past = !page.past;
            cx.notify();
        });
        let lines = self
            .past
            .then(|| column(t.space.s2).children(all.iter().map(|entry| did(entry, cx))));
        Some(folds("helper-past", self.past, "what the helper did", turn, cx).children(lines))
    }

    fn details(&self, detail: Option<&String>, cx: &Context<Self>) -> Option<Div> {
        let detail = detail.filter(|d| !d.is_empty())?;
        let t = Theme::get(cx);
        let turn = cx.listener(|page, _, _, cx| {
            page.details = !page.details;
            cx.notify();
        });
        let words = self
            .details
            .then(|| said(t.text.label, detail.clone()).text_color(t.colors.text_muted));
        Some(folds("helper-details", self.details, "details", turn, cx).children(words))
    }
}

/// A button that shows and hides what comes below it.
fn folds(id: &'static str, open: bool, what: &str, turn: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static, cx: &App) -> Div {
    let label = format!("{} {what}", if open { "Hide" } else { "Show" });
    column(Theme::get(cx).space.s2)
        .items_start()
        .child(Button::new(id, Kind::Quiet, label).on_click(turn))
}

/// One thing that the helper was asked to do.
fn did(entry: &AuditEntry, cx: &App) -> Div {
    let t = Theme::get(cx);
    let (verdict, tone) = match entry.verdict {
        AuditVerdict::Done => ("Done", Tone::Good),
        AuditVerdict::Refused => ("Refused", Tone::Warning),
        AuditVerdict::Failed => ("Failed", Tone::Danger),
    };
    let (region, now) = (Region::get(cx), crate::data::standing(cx).time());
    let at = moment(Timestamp(entry.at * 1000), now, &TimeZone::system(), region);
    let detail = (!entry.detail.is_empty()).then(|| said(t.text.label, entry.detail.clone()).text_color(t.colors.text_muted));
    let head = row(t.space.s2)
        .flex_wrap()
        .child(text(t.text.label).text_color(t.colors.text_muted).child(at))
        .child(badge(verdict, tone, cx))
        .child(said(t.text.body, entry.what.clone()));
    column(t.space.s0).child(head).children(detail)
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let asked = self.helper.read(cx).asked.clone();
        let asked = asked.read(cx);
        let known: AnyElement = all(asked).draw("helper-now", |status| self.known(status, cx), cx);
        known
    }
}

/// So that a test can put a state where the engine has none: its helper is not included.
#[cfg(test)]
pub(super) fn answers(status: HelperStatus, cx: &mut App) {
    let asked = kept(Helper::new, cx).read(cx).asked.clone();
    asked.update(cx, |asked, cx| asked.answer(Ok(status), cx));
}

/// The engine did not say how the helper stands.
#[cfg(test)]
pub(super) fn is_not_told(cx: &mut App) {
    let asked = kept(Helper::new, cx).read(cx).asked.clone();
    let why = crate::dto::CommandError::internal("The helper could not be asked.");
    asked.update(cx, |asked, cx| asked.answer(Err(why), cx));
}

/// Somebody wants another job of it while one is at work.
#[cfg(test)]
pub(super) fn wants(action: HelperAction, cx: &mut App) {
    let doing = kept(Helper::new, cx).read(cx).doing.clone();
    doing.update(cx, |doing, cx| doing.begins(JobSpec::Helper { action }, does(action), cx));
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::helper::HelperHost;
    use dyno_core::helper_wire::{assess, HelperInfo, Probe, HELPER_API, MIN_HELPER_VERSION};

    /// Every state that the engine can find, with what the person can do about it.
    #[test]
    fn the_helpers_states_each_have_a_way_on() {
        let info = |api, version: &str| HelperInfo {
            version: version.into(),
            api,
            host: HelperHost::Linux,
            agent_exe: "/x".into(),
        };
        let good = || info(HELPER_API, MIN_HELPER_VERSION);
        let of = |supported, probe| assess(HelperHost::Linux, supported, probe, MIN_HELPER_VERSION);
        let another = Probe::AnsweredOtherBuild {
            info: good(),
            recent: vec![],
            installed: None,
            bundled: "b".into(),
        };
        let old = info(HELPER_API + 1, MIN_HELPER_VERSION);
        use HelperAction::{Repair, TurnOn, Update};
        for (status, label, tone, act, off) in [
            (
                of(Err("No polkit here.".into()), Probe::Absent),
                "Not available here",
                Tone::Info,
                None,
                false,
            ),
            (of(Ok(()), Probe::Absent), "Off", Tone::Info, Some(TurnOn), false),
            (
                of(Ok(()), Probe::Silent("x".into())),
                "Not running",
                Tone::Warning,
                Some(Repair),
                true,
            ),
            (of(Ok(()), Probe::Starting("x".into())), "Starting", Tone::Info, None, false),
            (
                of(Ok(()), Probe::Foreign("x".into())),
                "Not trusted",
                Tone::Warning,
                Some(Repair),
                true,
            ),
            (
                of(Ok(()), Probe::Answered(old, vec![])),
                "Too old for this Dyno",
                Tone::Warning,
                Some(Update),
                true,
            ),
            (of(Ok(()), another), "Too old for this Dyno", Tone::Warning, Some(Update), true),
            (
                of(Ok(()), Probe::AnsweredOlder(good(), vec![])),
                "On, update available",
                Tone::Good,
                Some(Update),
                true,
            ),
            (of(Ok(()), Probe::Answered(good(), vec![])), "On", Tone::Good, None, true),
        ] {
            let face = face(status.state, false);
            assert_eq!(
                (face.label, face.tone, face.act, face.turns_off),
                (label, tone, act, off),
                "{status:?}"
            );
            assert!(!status.message.is_empty(), "{status:?}");
        }
        // The engine finds this one only on a computer with a damaged helper.
        let missing = face(HelperState::Missing, false);
        assert_eq!(
            (missing.label, missing.tone, missing.act),
            ("Needs repair", Tone::Warning, Some(Repair))
        );
        // One that doesn't come up can be repaired after a while.
        let late = face(HelperState::Starting, true);
        assert_eq!((late.tone, late.act, late.turns_off), (Tone::Warning, Some(Repair), true));
    }

    #[test]
    fn it_looks_soon_while_the_helper_is_on_its_way() {
        for (waited, wanted) in [
            (Some(0), 2),
            (Some(2), 4),
            (Some(6), 8),
            (Some(14), 15),
            (Some(179), 15),
            (Some(194), 60),
            (None, 60),
        ] {
            assert_eq!(pause(waited.map(Duration::from_secs)).as_secs(), wanted, "after {waited:?}");
        }
    }
}
