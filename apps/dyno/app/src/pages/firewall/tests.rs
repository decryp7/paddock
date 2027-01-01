//! The page in a window in memory, with a real agent that reads a firewall that isn't there.

use crate::app::tests::Stage;
use dyno_agent::firewall::Readers;
use dyno_core::firewall::{
    FirewallProfile, FirewallReader, FirewallRule, FirewallSource, FirewallSwitch, ProfileState, RuleAction, RuleDirection, RuleSource,
    RULES_HIDDEN,
};
use dyno_core::metrics::Reading;
use dyno_core::ports::PlatformError;
use gpui::test_support::Page;
use gpui::TestAppContext;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::Duration;

/// What a made-up firewall says.
struct Says(Result<FirewallSource, String>);

impl FirewallReader for Says {
    fn read(&self) -> Result<FirewallSource, PlatformError> {
        self.0.clone().map_err(PlatformError::Failed)
    }
}

fn rule(name: &str, action: RuleAction) -> FirewallRule {
    FirewallRule {
        ports: Reading::Available(Some("443".into())),
        ..FirewallRule::new(RuleSource::ApplicationFirewall, name, RuleDirection::In, action)
    }
}

fn firewall(rules: Vec<FirewallRule>) -> FirewallSource {
    FirewallSource {
        states: vec![ProfileState {
            profile: FirewallProfile::All,
            enabled: Reading::Available(true),
        }],
        switches: vec![(FirewallSwitch::Stealth, Reading::Unavailable("The tool did not say.".into()))],
        note: Some("Another firewall may be in charge.".into()),
        ..FirewallSource::new(RuleSource::ApplicationFirewall)
    }
    .with_rules(rules)
}

fn reads(stage: &Stage, says: Result<FirewallSource, String>) {
    let readers: Readers = vec![(RuleSource::ApplicationFirewall, Box::new(Says(says)))];
    stage.agent.shared().firewall.use_readers(readers);
}

fn page(cx: &TestAppContext, says: Result<FirewallSource, String>) -> (Stage, Page) {
    let stage = Stage::new(cx);
    reads(&stage, says);
    let main = stage.main();
    main.resize(1280.0, 1000.0);
    main.click("firewall");
    (stage, main)
}

#[gpui::test]
fn a_firewall_has_its_states_its_note_and_its_rules(cx: &mut TestAppContext) {
    let (stage, main) = page(
        cx,
        Ok(firewall(vec![rule("Player", RuleAction::Allow), rule("Mail", RuleAction::Block)])),
    );
    stage.until("it is read", || main.shows("row-1"));
    for words in [
        "macOS Application Firewall",
        "Firewall: On",
        "Stealth mode: Not known",
        "Not known: Stealth mode. The tool did not say.",
        "Another firewall may be in charge.",
        "2\u{a0}rules.",
    ] {
        assert!(main.shows(words), "{words}");
    }
    // A chosen rule says everything, also what the window has no room for.
    main.resize(700.0, 1000.0);
    main.click("row-0");
    let whole =
        "Name: Player. Direction: Incoming. Action: Allow. On: Yes. Program: Any. Ports: 443. Addresses: Any. Network: All networks. \
         Other limits: –";
    assert!(main.shows(whole));
}

/// Nothing on the page may look like a setting then: no "off", no "0 rules".
#[gpui::test]
fn a_firewall_that_could_not_be_read_says_only_why(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, Err("The tool did not answer.".into()));
    stage.until("it is asked", || main.shows("The tool did not answer."));
    assert!(main.shows("macOS Application Firewall"));
    assert!(!main.shows("0\u{a0}rules.") && !main.shows("row-0"));
    assert!(!main.shows("The rules are not known. The tool did not answer."), "once is enough");
}

/// The agent answers that it still reads. The page has a way to ask again, which gets the rules.
#[gpui::test]
fn a_refusal_of_the_agent_can_be_tried_again(cx: &mut TestAppContext) {
    struct Slow(Mutex<Receiver<()>>);
    impl FirewallReader for Slow {
        fn read(&self) -> Result<FirewallSource, PlatformError> {
            // It ends when the test drops the other end.
            assert!(self.0.lock().unwrap().recv().is_err());
            Ok(firewall(vec![rule("Player", RuleAction::Allow)]))
        }
    }
    let stage = Stage::new(cx);
    let (goes_on, waits) = channel();
    let readers: Readers = vec![(RuleSource::ApplicationFirewall, Box::new(Slow(Mutex::new(waits))))];
    let shared = stage.agent.shared().clone();
    shared.firewall.use_readers(readers);
    // clock: expires — a read that doesn't end
    shared.firewall.wait_at_most(Duration::from_millis(100));
    let main = stage.main();
    main.resize(1280.0, 1000.0);
    main.click("firewall");
    stage.until("it is refused", || main.shows("Try again"));
    assert!(!main.shows("row-0") && !main.shows("macOS Application Firewall"));
    // The second read ends, however late.
    shared.firewall.wait_at_most(paddock_testkit::HANG_GUARD);
    drop(goes_on);
    main.click("Try again");
    stage.until("the rules are there", || main.shows("row-0"));
    assert!(!main.shows("Try again"));
}

/// The states were read, the list of rules was not. One of them doesn't stand for the other, and what is left out is counted.
#[gpui::test]
fn rules_that_are_missing_are_said_and_not_none(cx: &mut TestAppContext) {
    let unread = FirewallSource {
        rules: Reading::unavailable("The list did not come."),
        rule_count: Reading::unavailable("The list did not come."),
        ..firewall(Vec::new())
    };
    let (stage, main) = page(cx, Ok(unread));
    stage.until("it is read", || main.shows("The rules are not known. The list did not come."));
    assert!(main.shows("Firewall: On") && !main.shows("0\u{a0}rules.") && !main.shows("row-0"));
    reads(
        &stage,
        Ok(firewall(vec![rule("Player", RuleAction::Allow)]).leaving_out(Some(3), "Dyno does not understand every condition.")),
    );
    main.click("read-firewall");
    stage.until("what is left out is said", || {
        main.shows("3\u{a0}more rules are not listed. Dyno does not understand every condition.")
    });
    assert!(main.shows("1\u{a0}rule.") && main.shows("row-0"));
}

/// A firewall that only an administrator reads has the way to it, and no rules. Whoever may not see the rules sees how many there are.
#[gpui::test]
fn what_needs_an_administrator_has_the_way_to_it(cx: &mut TestAppContext) {
    let counted = FirewallSource {
        rule_count: Reading::Available(12),
        rules: Reading::unavailable(RULES_HIDDEN),
        ..firewall(Vec::new())
    };
    let (stage, main) = page(cx, Ok(counted));
    let only = "12\u{a0}rules. Only the owner of this computer or an administrator sees them.";
    stage.until("it is read", || main.shows(only));
    assert!(!main.shows("row-0"));
    // Windows has no firewall that needs the helper.
    let helped = [
        ("macos", "macOS packet filter (pf)", "pf-step"),
        ("linux", "Linux nftables", "nftables-step"),
    ];
    for (_, name, button) in helped.into_iter().filter(|(os, ..)| *os == std::env::consts::OS) {
        assert!(main.shows(name), "{name}");
        main.resize(1280.0, 800.0);
        let wide = main.bounds(button).unwrap().size.width;
        assert!(f32::from(wide) <= 320.0, "it is as wide as its words, not as the card: {wide:?}");
    }
}

/// What was read before does not stay under the new time.
#[gpui::test]
fn read_again_it_shows_what_is_there_then(cx: &mut TestAppContext) {
    let (stage, main) = page(
        cx,
        Ok(firewall(vec![rule("Player", RuleAction::Allow), rule("Mail", RuleAction::Block)])),
    );
    stage.until("it is read", || main.shows("2\u{a0}rules."));
    reads(&stage, Ok(firewall(Vec::new())));
    main.click("read-firewall");
    stage.until("it is read again", || main.shows("0\u{a0}rules."));
    assert!(!main.shows("row-0"));
    // Opened again, the page reads by itself.
    reads(&stage, Ok(firewall(vec![rule("Browser", RuleAction::Allow)])));
    main.click("dashboard").click("firewall");
    stage.until("it is read once more", || main.shows("1\u{a0}rule."));
    main.click("row-0");
    let whole =
        "Name: Browser. Direction: Incoming. Action: Allow. On: Yes. Program: Any. Ports: 443. Addresses: Any. Network: All networks. \
         Other limits: –";
    assert!(main.shows(whole));
}

/// No request changes a firewall, and the page has no other one than the question.
#[test]
fn the_page_sends_only_the_question() {
    let page = include_str!("mod.rs");
    let requests: Vec<_> = page
        .match_indices("Request::")
        .map(|(i, _)| page[i..].split([',', ')', ' ']).next())
        .collect();
    assert_eq!(requests, [Some("Request::Firewall")]);
    for sends in ["act(", "job::run", "How::Job", "Asker"] {
        assert!(!page.contains(sends) && !include_str!("model.rs").contains(sends), "{sends}");
    }
}

/// The names by which people know them (618).
#[test]
fn each_firewall_has_its_name() {
    let names = [
        (RuleSource::WindowsFirewall, "Windows Defender Firewall"),
        (RuleSource::ApplicationFirewall, "macOS Application Firewall"),
        (RuleSource::Pf, "macOS packet filter (pf)"),
        (RuleSource::Nftables, "Linux nftables"),
    ];
    for (source, name) in names {
        assert_eq!(super::model::name(source), name);
    }
}
