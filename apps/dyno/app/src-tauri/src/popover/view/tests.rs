//! The popup with values that a test gives it, as the engine would.

use super::*;
use crate::app::tests::Stage;
use crate::link::Sink;
use dyno_core::disk::volume::Freshness;
use dyno_core::widgets::dashboard::ValueTone;
use dyno_core::widgets::popover_values::{AlarmRow, Level, PopoverValue, VolumeRow};
use gpui::test_support::Page;
use gpui::{size, TestAppContext};
use paddock_widgets::{WidgetAction, WidgetState};

const NOW: i64 = 1_800_000_000_000;

type State = WidgetState<PopoverValue, WidgetActionId>;

/// The popup in a window as wide and high as the space in its card.
struct Shown<'a> {
    stage: &'a Stage,
    popup: Entity<Popup>,
    page: Page,
}

impl<'a> Shown<'a> {
    fn new(stage: &'a Stage) -> Self {
        let shell = stage.shell();
        // The shell asks at a reading of the agent, so without them an answer may never come.
        *shell.shut.lock().unwrap() = false;
        let (page, popup) = stage.alone("popup", |_, cx| Popup::new(shell, cx));
        // The layout comes from the agent too, and before it is there nothing waits.
        let is_there = |id: &str| page.shows(&format!("popup-{id}")) && !page.shows(&format!("{id}-waits"));
        stage.until("its values are there", || {
            if !["active-alarms", "disk-space"].iter().all(|id| is_there(id)) {
                return false;
            }
            // A reading that is on its way ends first.
            let shell = stage.shell();
            let mut shut = shell.shut.lock().unwrap();
            *shut = shell.popover_is_quiet();
            *shut
        });
        // From now on only the test gives values: nothing is on its way, and the last answer is drawn.
        stage.rests();
        let this = Self { stage, popup, page };
        this.is_high(720.0);
        this
    }

    /// The agent has news of the drives, as it can at any moment. Until the person asks, nobody wants the values again.
    fn hears_of_the_drives(&self) {
        let shell = self.stage.shell();
        shell.disk_volumes(dyno_core::process::ListOrReason::capped(vec![]));
        self.stage.rests();
        assert!(!shell.popover_refresh_wanted());
    }

    fn is_high(&self, high: f32) {
        // The card's edge and the space inside it.
        let around = 2.0 * (f32::from(self.stage.cx.read(|cx| Theme::get(cx).space.s4)) + 1.0);
        let size = size(px(WIDTH as f32 - around), px(high - around));
        self.page.resize(size.width.into(), size.height.into());
        self.stage.cx.run_until_parked();
    }

    fn gives(&self, id: &str, state: State) {
        let set = |popup: &mut Popup, cx: &mut Context<Popup>| {
            let all = &mut popup.values.surface.placements;
            all.iter_mut().find(|p| p.id.as_str() == id).expect("it is in the popup").state = state;
            cx.notify();
        };
        self.stage.cx.update(|cx| self.popup.update(cx, set));
        self.stage.cx.run_until_parked();
    }

    /// How far its widgets can be scrolled.
    fn scrolls(&self) -> f32 {
        self.stage.cx.read(|cx| self.popup.read(cx).place.max_offset().y.into())
    }
}

fn ready(value: PopoverValue) -> State {
    WidgetState::Ready {
        value,
        as_of: NOW,
        stale_since: None,
    }
}

fn alarms(count: u64, more: usize) -> State {
    let one = |id| AlarmRow {
        id,
        title: format!("Alarm {id}"),
        level: Level::Info,
        since: NOW,
        not_known_since: None,
        acknowledged: false,
    };
    ready(PopoverValue::ActiveAlarms {
        rows: (0..count).map(one).collect(),
        more: more.try_into().unwrap(),
        not_read: vec![],
    })
}

fn volumes(count: u64) -> State {
    let one = |n: u64| VolumeRow {
        id: format!("/{n}"),
        name: format!("Volume {n}"),
        used_percent: Some(50.0),
        free_bytes: Some(500_000_000_000),
        total_bytes: Some(1_000_000_000_000),
        tone: ValueTone::Ok,
        reachable: true,
        measured_at: None,
        freshness: Freshness::Fresh,
    };
    ready(PopoverValue::DiskSpace {
        rows: (0..count).map(one).collect(),
        more: 0,
    })
}

fn failed(id: &str) -> State {
    WidgetState::Error {
        title: "Couldn't read this".into(),
        cause: Some("The agent could not open the file.".into()),
        next: Some(WidgetAction {
            action: WidgetActionId::Retry(paddock_widgets::PlacementId::new(id).unwrap()),
            label: "Try again".into(),
        }),
    }
}

/// Each list keeps its height, and every row of it can be reached. What was cut is said, with the way to all.
#[gpui::test]
fn long_lists_scroll_in_the_popup(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    shown.gives("active-alarms", alarms(200, 5));
    shown.gives("disk-space", volumes(30));
    let page = &shown.page;
    assert!(page.shows("Alarm 0") && !page.shows("Alarm 199"));
    let edge = |name: &str| page.bounds(name).unwrap().bottom();
    assert!(edge("Volume 0") < edge("popup-disk-space") && edge("Volume 29") > edge("popup-disk-space"));
    assert!(page.shows("Showing the 200 most severe of 205."));
    page.scroll("Alarm 0", 0.0, -20_000.0);
    assert!(page.shows("Alarm 199") && !page.shows("Alarm 0"));
    page.scroll("Volume 0", 0.0, -20_000.0);
    assert!(edge("Volume 29") < edge("popup-disk-space"));
    let button = page.bounds("Open alarms").unwrap();
    assert!(button.right() < page.bounds("popup-active-alarms").unwrap().right());
    page.click("Open alarms");
    stage.until("the page is open", || stage.main().shows("page-alarms"));
}

#[gpui::test]
fn a_widget_that_failed_is_asked_again(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    shown.hears_of_the_drives();
    shown.gives("disk-space", volumes(2));
    assert!(shown.page.shows("2\u{a0}volumes"));
    shown.gives("disk-space", failed("disk-space"));
    assert!(!shown.page.shows("2\u{a0}volumes"));
    assert!(shown.page.shows("Couldn't read this") && shown.page.shows("The agent could not open the file."));
    let shell = stage.shell();
    assert!(!shell.popover_refresh_wanted());
    shown.page.click("Try again");
    // The next reading of the agent brings them.
    stage.until("the values are wanted again", || shell.popover_refresh_wanted());
}

/// Nothing of the popup that everybody has at first is hidden below its edge, whatever state it is in.
#[gpui::test]
fn the_first_popup_shows_all_its_widgets_at_once(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    let ids = ["active-alarms", "disk-space", "cpu-memory"];
    assert_eq!(shown.scrolls(), 0.0, "as it is");
    for id in ids {
        shown.gives(id, failed(id));
    }
    assert_eq!(shown.scrolls(), 0.0, "all failed");
    for id in ids {
        let state = WidgetState::Empty {
            title: "No volume".into(),
            detail: "Choose another one to see its space.".into(),
            next: Some(WidgetAction {
                action: WidgetActionId::CustomizeWidgets,
                label: "Choose a volume".into(),
            }),
            calm: false,
        };
        shown.gives(id, state);
    }
    assert_eq!(shown.scrolls(), 0.0, "all empty");
    stage.agent_goes();
    stage.until("the popup says it", || shown.page.shows("Agent stopped"));
    assert_eq!(shown.scrolls(), 0.0, "all old, with the message");
    // It can see that something doesn't fit.
    shown.is_high(320.0);
    assert!(shown.scrolls() > 0.0);
}

/// 890: beside the alarms that are there stands that others could not be read, and why.
#[gpui::test]
fn alarms_that_could_not_be_read_are_named_beside_the_others(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    shown.gives("active-alarms", alarms(2, 0));
    assert!(!shown.page.shows("others-not-read") && shown.page.shows("2 active"));
    let mut some = alarms(2, 0);
    if let WidgetState::Ready {
        value: PopoverValue::ActiveAlarms { not_read, .. },
        ..
    } = &mut some
    {
        not_read.push("One saved alarm is damaged.".into());
    }
    shown.gives("active-alarms", some);
    assert!(shown.page.shows("There may be others: One saved alarm is damaged.") && shown.page.shows("at least 2 active"));
}

/// The Tab key goes through the widgets from the top, and then to the buttons.
#[gpui::test]
fn the_tab_key_follows_the_order_of_the_widgets(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = || {
        let shown = Shown::new(&stage);
        shown.hears_of_the_drives();
        shown.gives("active-alarms", alarms(1, 0));
        shown.gives("disk-space", failed("disk-space"));
        shown
    };
    let second = shown();
    second.page.press("tab tab enter");
    stage.until("the drive was asked again", || stage.shell().popover_refresh_wanted());
    shown().page.press("tab enter");
    stage.until("the alarm leads to its page", || stage.main().shows("page-alarms"));
}

/// Something that came while the popup was open made it higher than its window. Nothing else happens before the first key.
#[gpui::test]
fn the_keys_reach_what_grew_below_the_edge(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    shown.gives("disk-space", volumes(0));
    shown.is_high(460.0);
    assert_eq!(shown.scrolls(), 0.0);
    assert!(!shown.page.shows("more-below-popup"));
    shown.gives("disk-space", volumes(6));
    assert!(shown.scrolls() > 0.0 && shown.page.shows("more-below-popup"));
    let top = || shown.page.bounds("popup-cpu-memory").unwrap().top();
    let before = top();
    shown.page.press("tab end");
    assert!(top() < before);
}

/// Each long list takes the keyboard itself, so that its end can be read without a mouse.
#[gpui::test]
fn the_keys_reach_the_end_of_each_list(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    shown.gives("active-alarms", alarms(200, 0));
    shown.gives("disk-space", volumes(30));
    let page = &shown.page;
    let edge = |name: &str| page.bounds(name).unwrap().bottom();
    let ends = || (page.shows("Alarm 199"), edge("Volume 29") < edge("popup-disk-space"));
    assert_eq!(ends(), (false, false));
    assert!(page.shows("more-below-active-alarms-place") && page.shows("more-below-disk-space-place"));
    let mut was = Vec::new();
    // As many as a person would press: the rows in sight take the keyboard too.
    for _ in 0..60 {
        page.press("tab end");
        was.push(ends());
        if ends() == (true, true) {
            return;
        }
    }
    panic!("{was:?}");
}

/// An agent that is there and says nothing is not called stopped.
#[gpui::test]
fn a_widget_without_values_says_what_the_agent_does(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    let says = |kind| {
        let set = |popup: &mut Popup, cx: &mut Context<Popup>| {
            popup.values.surface.placements.retain(|p| p.id.as_str() != "cpu-memory");
            popup.values.notice_kind = kind;
            cx.notify();
        };
        stage.cx.update(|cx| shown.popup.update(cx, set));
        stage.cx.run_until_parked();
        [
            "cpu-memory-waits",
            "Not known while the agent is stopped.",
            "Not known while the agent sends nothing.",
        ]
        .map(|words| shown.page.shows(words))
    };
    assert_eq!(says(None), [true, false, false]);
    assert_eq!(says(Some(PopoverNoticeKind::AgentStopped)), [false, true, false]);
    assert_eq!(says(Some(PopoverNoticeKind::AgentSilent)), [false, false, true]);
}

/// Nobody can say whether it still holds, so its row doesn't look like one that is true at this moment.
#[gpui::test]
fn an_alarm_that_nobody_can_judge_says_since_when(cx: &mut TestAppContext) {
    let stage = Stage::new(cx);
    let shown = Shown::new(&stage);
    shown.gives("active-alarms", alarms(1, 0));
    let words = |page: &Page| {
        let at = stage.cx.read(|cx| {
            let zone = shown.popup.read(cx).zone.clone();
            crate::pages::words::moment(dyno_core::time::Timestamp(NOW), data::standing(cx).time(), &zone, Region::get(cx))
        });
        page.shows(&format!("Not known since {at}"))
    };
    assert!(!words(&shown.page));
    let WidgetState::Ready {
        value: PopoverValue::ActiveAlarms { mut rows, more, not_read },
        as_of,
        stale_since,
    } = alarms(1, 0)
    else {
        unreachable!("it is made that way")
    };
    rows[0].not_known_since = Some(NOW);
    let value = PopoverValue::ActiveAlarms { rows, more, not_read };
    shown.gives("active-alarms", WidgetState::Ready { value, as_of, stale_since });
    assert!(words(&shown.page));
}
