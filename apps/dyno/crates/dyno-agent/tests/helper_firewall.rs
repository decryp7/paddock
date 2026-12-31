#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Firewall through a REAL helper dispatcher (helper-wiring plan section 2.2 and 4.2): the wire, the restriction table's counts for a
//! caller who is not the owner, and the agent's centre (which sets `via` itself) are the real ones; `nft` is a fixed reader.
//! The last test asks a whole agent, over its own connection.

use dyno_agent::cli::{ask, connect};
use dyno_agent::firewall::FirewallCentre;
use dyno_agent::helper_first::CentrePort;
use dyno_agent::paths::Dirs;
use dyno_agent::Running;
use dyno_core::firewall::{FirewallRule, FirewallSource, RuleAction, RuleDirection, RuleSource};
use dyno_core::helper::HelperHost;
use dyno_core::metrics::Reading;
use dyno_core::protocol::{Reply, Request};
use dyno_core::read_via::ReadVia;
use dyno_platform::fake::Fake;
use std::sync::Arc;

#[path = "common/helper_rig.rs"]
mod helper_rig;
use helper_rig::{centre_over, dispatcher, wiring, Caller, DispatcherTransport, Readers};

fn nft() -> FirewallSource {
    let rule = |i: usize| FirewallRule {
        ports: Reading::Available(Some("22".into())),
        ..FirewallRule::new(RuleSource::Nftables, format!("rule {i}"), RuleDirection::In, RuleAction::Allow)
    };
    FirewallSource::new(RuleSource::Nftables).with_rules((0..3).map(rule).collect())
}

fn view_as(caller: Caller) -> FirewallSource {
    let scratch = paddock_testkit::canonical_tempdir();
    let dir = scratch.join("helper");
    std::fs::create_dir_all(&dir).unwrap();
    let d = dispatcher(
        HelperHost::Linux,
        Readers {
            firewall: nft(),
            ..Readers::default()
        },
        &dir,
    );
    let c = Arc::new(centre_over(DispatcherTransport::new(d, caller), HelperHost::Linux));
    let centre = FirewallCentre::new(HelperHost::Linux, vec![], vec![RuleSource::Nftables]);
    centre.bind_helper(Arc::new(CentrePort(c)));
    let v = centre.view(dyno_core::read_at::Wants::WhatIsKept).unwrap().into_value();
    v.sources.into_iter().next().unwrap()
}

#[test]
fn the_owner_gets_the_rules_and_the_card_says_the_helper_read_them() {
    let s = view_as(Caller::Owner);
    assert_eq!((s.rules.value().map(Vec::len), s.via), (Some(3), ReadVia::Helper));
}

#[test]
fn another_account_gets_the_count_and_not_the_rules() {
    let s = view_as(Caller::Other);
    assert_eq!(
        (s.rule_count, s.rules.value(), s.via),
        (Reading::Available(3), None, ReadVia::Helper)
    );
}

/// An agent in a test's own folder starts no program that reads the firewall of this computer (ER-14).
#[test]
fn an_agent_in_a_folder_of_its_own_says_that_it_does_not_look() {
    for (host, source) in [
        (HelperHost::Macos, RuleSource::ApplicationFirewall),
        (HelperHost::Windows, RuleSource::WindowsFirewall),
    ] {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = Dirs::at(tmp.path().join("data"));
        let fake = Fake::new();
        let helper = DispatcherTransport::new(dispatcher(host, Readers::default(), tmp.path()), Caller::Owner);
        let running = Running::start_with_helper(
            dirs.clone(),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
            wiring(helper, host),
        )
        .unwrap();
        let answer = ask(&connect(&dirs).unwrap().0, Request::Firewall);
        running.stop();
        let Ok(Reply::Firewall(view)) = answer else {
            panic!("{host:?}: {answer:?}")
        };
        let first = &view.value().sources[0];
        assert_eq!(first.source, source);
        assert!(
            matches!(&first.via, ReadVia::Unavailable { reason, .. } if reason.contains("a folder of its own")),
            "{host:?}: {first:?}"
        );
    }
}
