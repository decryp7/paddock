//! The helper and the disk health tool in the settings, with a made-up helper at the agent: jobs that really run, a helper that is on its
//! way for long, and one that changes by itself.

use super::tests::page;
use super::*;
use crate::app::tests::Stage;
use crate::data::asked::Heard;
use crate::testrig::{Is, MadeUpHelper};
use dyno_core::helper::HelperHost;
use dyno_core::helper_wire::HelperAction;
use dyno_core::tool_offer::{smartmontools_offer, InstalledTool, PinFacts, ToolOffer, ToolSource};
use gpui::test_support::Page;
use gpui::TestAppContext;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

const TURN_ON: &str = "Turn on administrator readings";
const REPAIR: &str = "Repair the helper";
// clock: data — the windows' clock stands still until the test moves it
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// A window whose agent has this helper.
fn with_helper(is: Is, cx: &mut TestAppContext) -> (Stage, Arc<MadeUpHelper>, Sender<Result<(), String>>) {
    let stage = Stage::new(cx);
    let (helper, answer) = MadeUpHelper::new(is);
    stage.agent_goes();
    stage.agent.helper_is(helper.clone());
    stage.next_agent();
    stage.cx.update(|cx| cx.set_global(Heard::default()));
    (stage, helper, answer)
}

fn all_answered(stage: &Stage) {
    stage.until("every answer is there", || {
        stage.cx.update(|cx| cx.global::<Heard>().waiting.is_empty())
    });
}

/// Lets time pass in steps, so that whoever asks now and then does.
fn passes(stage: &Stage, step: Duration, times: u32) {
    for _ in 0..times {
        stage.later(step);
        all_answered(stage);
    }
}

/// Whether this was asked since the last look.
fn was_asked(stage: &Stage, what: &str) -> bool {
    let asked = stage.cx.update(|cx| std::mem::take(&mut cx.global_mut::<Heard>().asked));
    asked.iter().any(|name| name.ends_with(what))
}

fn offered(installed: Option<ToolSource>) -> ToolOffer {
    let pin = PinFacts {
        version: "7.5".into(),
        size: 1_500_000,
        from: "example.org".into(),
        licence: "GPL-2.0-or-later".into(),
        source_url: "https://example.org/key".into(),
    };
    let installed = installed.map(|source| InstalledTool {
        version: "7.5".into(),
        source,
    });
    smartmontools_offer(HelperHost::Windows, Some(pin), true, installed)
}

/// What a job does stands on the page while the agent works at it, and nothing else can begin.
#[gpui::test]
fn a_job_at_work_says_what_it_does_and_no_other_begins(cx: &mut TestAppContext) {
    let (stage, helper, answer) = with_helper(Is::Off, cx);
    let page = page(&stage, "helper");
    stage.until("the helper is off", || page.shows(TURN_ON));
    page.click(TURN_ON);
    stage.until("the system asks the person", || helper.prompts.load(Ordering::SeqCst) == 1);
    let says = "Dyno asks the system for permission, then starts the helper.";
    let cancel = "Cancel works until the system asks for your permission. If you choose Cancel or No there instead, nothing is installed \
                  or changed.";
    stage.until("how far it is stands there", || !page.shows("Starting…"));
    for words in ["Turning on", says, cancel] {
        assert!(page.shows(words), "{words}");
    }
    for gone in ["Off", TURN_ON, "helper-again"] {
        assert!(!page.shows(gone), "{gone}");
    }
    stage.cx.update(|cx| helper::wants(HelperAction::TurnOff, cx));
    stage.cx.run_until_parked();
    assert!(page.shows("Turning on") && !page.shows("Turning off"));
    answer.send(Ok(())).unwrap();
    stage.until("the helper is on", || page.shows("On"));
    assert!(page.shows("Turn off administrator readings") && !page.shows(cancel) && !page.shows("helper-ended"));
    assert_eq!(helper.prompts.load(Ordering::SeqCst), 1);
}

/// The helper was installed and doesn't come up. The person doesn't have to wait for the end of that.
#[gpui::test]
fn a_job_at_work_can_be_cancelled(cx: &mut TestAppContext) {
    let (stage, helper, answer) = with_helper(Is::Off, cx);
    helper.hangs.store(true, Ordering::SeqCst);
    let page = page(&stage, "helper");
    stage.until("the helper is off", || page.shows(TURN_ON));
    page.click(TURN_ON);
    answer.send(Ok(())).unwrap();
    stage.until("how far it is stands there", || page.shows("Cancel"));
    page.click("Cancel");
    stage.until("it has ended", || page.shows("helper-ended"));
    assert!(page.shows("Stopped before it finished."), "the person's own wish is no failure");
    assert!(!page.shows("Turning on"));
}

/// The person says no to the system. The page says that nothing came of it, and the same button is there.
#[gpui::test]
fn after_a_no_to_the_system_it_can_be_tried_again(cx: &mut TestAppContext) {
    let (stage, helper, answer) = with_helper(Is::Off, cx);
    let page = page(&stage, "helper");
    stage.until("the helper is off", || page.shows(TURN_ON));
    page.click(TURN_ON);
    stage.until("the system asks the person", || helper.prompts.load(Ordering::SeqCst) == 1);
    answer.send(Err("You chose Cancel, so nothing was installed.".into())).unwrap();
    stage.until("it says why", || page.shows("helper-ended"));
    stage.until("it was read again", || page.shows(TURN_ON));
    assert!(page.shows("Off") && !page.shows("Turning on"));
}

// clock: data — the windows' clock stands still until the test moves it
/// A new look at the same state is no new start: the way to repair it would never come for somebody who looks often.
#[gpui::test]
fn a_helper_that_starts_for_long_can_be_repaired_also_after_another_look(cx: &mut TestAppContext) {
    let (stage, helper, _answer) = with_helper(Is::Starting, cx);
    let page = page(&stage, "helper");
    stage.until("it starts", || page.shows("Starting"));
    assert!(!page.shows(REPAIR));
    passes(&stage, Duration::from_secs(15), 11);
    assert!(!page.shows(REPAIR) && !page.shows("helper-late"), "3 minutes are not over");
    page.click("helper-again");
    all_answered(&stage);
    passes(&stage, Duration::from_secs(15), 2);
    assert!(page.shows(REPAIR) && page.shows("helper-late"));
    page.click("helper-again");
    all_answered(&stage);
    assert!(page.shows(REPAIR), "after another look");
    page.vanish();
    let page = self::page(&stage, "helper");
    all_answered(&stage);
    assert!(page.shows(REPAIR), "after the settings were opened again");
    // Another state is another matter: when it starts once more, it has its time again.
    helper.now(Is::On);
    passes(&stage, LONGEST_PAUSE, 1);
    assert!(page.shows("On") && !page.shows(REPAIR));
    helper.now(Is::Starting);
    passes(&stage, LONGEST_PAUSE, 1);
    assert!(page.shows("Starting") && !page.shows(REPAIR));
}

// clock: data — the windows' clock stands still until the test moves it
/// One question without an answer doesn't make the page look seldom, or often.
#[gpui::test]
fn an_unanswered_question_keeps_the_pace(cx: &mut TestAppContext) {
    let (stage, _helper, _answer) = with_helper(Is::Starting, cx);
    let page = page(&stage, "helper");
    stage.until("it starts", || page.shows("Starting"));
    passes(&stage, Duration::from_secs(15), 3);
    stage.cx.update(helper::is_not_told);
    was_asked(&stage, "helper::Now");
    stage.later(Duration::from_secs(14));
    stage.cx.run_until_parked();
    assert!(!was_asked(&stage, "helper::Now"), "before its time");
    stage.later(Duration::from_secs(1));
    stage.cx.run_until_parked();
    assert!(was_asked(&stage, "helper::Now"));
}

/// Somebody turns the helper on elsewhere while only the tool's section is open.
#[gpui::test]
fn the_tool_is_asked_for_again_when_the_helper_changes(cx: &mut TestAppContext) {
    let (stage, helper, _answer) = with_helper(Is::Off, cx);
    let page = page(&stage, "disk-tool");
    stage.until("the agent said what there is", || page.shows("tool-again"));
    all_answered(&stage);
    was_asked(&stage, "tool::Offer");
    helper.now(Is::On);
    passes(&stage, LONGEST_PAUSE, 1);
    assert!(was_asked(&stage, "tool::Offer"));
}

/// The installation worked, and still nothing is there. Silence would look as if the click had done nothing.
#[gpui::test]
fn an_installed_tool_that_is_not_seen_is_said(cx: &mut TestAppContext) {
    let (stage, _helper, _answer) = with_helper(Is::On, cx);
    let page = page(&stage, "disk-tool");
    stage.until("the agent said what there is", || page.shows("tool-again"));
    // An answer of the agent that is still on its way would take the place of these.
    all_answered(&stage);
    stage.cx.update(|cx| tool::answers(offered(None), cx));
    assert!(page.shows("tool-install") && !page.shows("tool-unseen"));
    stage.cx.update(tool::is_over);
    stage.cx.update(|cx| tool::answers(offered(None), cx));
    assert!(page.shows("tool-unseen") && page.shows("tool-again"));
    stage.cx.update(|cx| tool::answers(offered(Some(ToolSource::Helper)), cx));
    assert!(page.shows("Installed (version 7.5)") && !page.shows("tool-unseen"));
    stage.cx.update(|cx| tool::answers(offered(None), cx));
    assert!(
        !page.shows("tool-unseen"),
        "it was seen once, so this is not about the installation"
    );
}

/// What a person has to know before the click.
#[gpui::test]
fn the_page_says_first_what_the_system_will_ask_and_what_comes(cx: &mut TestAppContext) {
    let (stage, helper, _answer) = with_helper(Is::Off, cx);
    let helper_page = page(&stage, "helper");
    stage.until("the helper is off", || helper_page.shows(TURN_ON));
    let asks = "Your desktop asks you to authenticate (polkit) so Dyno can install its helper. Each change asks once.";
    let reads = "It reads system details that need administrator rights. It installs or removes only itself. On Windows it also installs \
                 the disk-health tool when you ask; on macOS, and on Linux with the .deb package, it also sets Dyno's own scheduled wakes.";
    for words in [asks, reads, "Turning it on adds:"] {
        assert!(helper_page.shows(words), "{words}");
    }
    helper.now(Is::On);
    helper_page.click("helper-again");
    stage.until("the helper is on", || helper_page.shows("Dyno also shows:"));
    assert!(helper_page.shows(reads) && !helper_page.shows(asks));
    let page: Page = page(&stage, "disk-tool");
    stage.until("the agent said what there is", || page.shows("tool-again"));
    all_answered(&stage);
    stage.cx.update(|cx| tool::answers(offered(None), cx));
    let facts =
        "smartmontools 7.5, 1.5\u{a0}MB from example.org. Licence GPL-2.0-or-later. Dyno checks the size and the SHA-256 that it knows \
                 before the helper installs it, and keeps no copy of the installer.";
    assert!(page.shows(facts));
}
