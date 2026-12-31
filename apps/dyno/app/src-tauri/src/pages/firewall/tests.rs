//! The page in a window in memory, with a real agent that reads a firewall that isn't there.

use crate::app::tests::Stage;
use dyno_agent::firewall::Readers;
use dyno_core::firewall::{
    FirewallProfile, FirewallReader, FirewallRule, FirewallSource, FirewallSwitch, ProfileState, RuleAction, RuleDirection, RuleSource,
};
use dyno_core::metrics::Reading;
use dyno_core::ports::PlatformError;
use gpui::test_support::Page;
use gpui::TestAppContext;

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
        "Name: Player. Direction: Incoming. Action: Allow. On: Yes. Program: Any. Ports: 443. Addresses: Any. Network: All networks";
    assert!(main.shows(whole));
}

/// Nothing on the page may look like a setting then: no "off", no "0 rules".
#[gpui::test]
fn a_firewall_that_could_not_be_read_says_only_why(cx: &mut TestAppContext) {
    let (stage, main) = page(cx, Err("The tool did not answer.".into()));
    stage.until("it is asked", || main.shows("The tool did not answer."));
    assert!(main.shows("macOS Application Firewall"));
    assert!(!main.shows("0\u{a0}rules.") && !main.shows("row-0"));
}

/// A firewall that only an administrator reads has the way to it, and no rules. Whoever may not see the rules sees how many there are.
#[gpui::test]
fn what_needs_an_administrator_has_the_way_to_it(cx: &mut TestAppContext) {
    let counted = FirewallSource {
        rule_count: 12,
        rules_hidden: true,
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
        assert!(main.shows(name) && main.shows(button), "{name}");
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
    reads(&stage, Ok(firewall(vec![rule("Player", RuleAction::Allow)])));
    main.click("dashboard").click("firewall");
    stage.until("it is read once more", || main.shows("1\u{a0}rule."));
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
