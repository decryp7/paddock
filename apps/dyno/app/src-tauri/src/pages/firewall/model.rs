//! What the page says about a firewall. What could not be read is "not known", with the reason: never off, allowed or "any".

use crate::pages::lines::{file, marked, short, words, Cell, Line};
use crate::pages::parts::Tone;
use crate::pages::words::{count, Short};
use dyno_core::firewall::{FirewallProfile, FirewallRule, FirewallSource, FirewallSwitch, RuleAction, RuleDirection, RuleSource};
use dyno_core::metrics::Reading;
use dyno_core::read_via::ReadVia;
use gpui::number::Region;

/// The name of a firewall.
pub(super) fn name(source: RuleSource) -> &'static str {
    match source {
        RuleSource::WindowsFirewall => "Windows Defender Firewall",
        RuleSource::ApplicationFirewall => "macOS Application Firewall",
        RuleSource::Pf => "macOS packet filter (pf)",
        RuleSource::Nftables => "Linux nftables",
    }
}

fn networks(profile: FirewallProfile) -> &'static str {
    match profile {
        FirewallProfile::Domain => "Domain networks",
        FirewallProfile::Private => "Private networks",
        FirewallProfile::Public => "Public networks",
        FirewallProfile::All => "All networks",
    }
}

/// Somebody read this firewall. Otherwise the line about the reader says why not, and there are no states and no counts.
pub(super) fn was_read(source: &FirewallSource) -> bool {
    matches!(source.via, ReadVia::Local | ReadVia::Helper)
}

/// What is on and off, one after the other.
pub(super) fn states(source: &FirewallSource) -> Vec<(String, Tone)> {
    let one = |what: &str, on: &Reading<bool>, off: Tone| match on {
        Reading::Available(true) => (format!("{what}: On"), Tone::Good),
        Reading::Available(false) => (format!("{what}: Off"), off),
        Reading::Unavailable(_) => (format!("{what}: Not known"), Tone::Info),
    };
    let profiles = source.states.iter().map(|s| one(state_of(s.profile), &s.enabled, Tone::Warning));
    // A switch that makes the firewall stricter is off on most computers, and that is no fault.
    let switches = source.switches.iter().map(|(switch, on)| one(what(*switch), on, Tone::Info));
    profiles.chain(switches).collect()
}

/// One switch for everything is the firewall itself.
fn state_of(profile: FirewallProfile) -> &'static str {
    match profile {
        FirewallProfile::All => "Firewall",
        one => networks(one),
    }
}

fn what(switch: FirewallSwitch) -> &'static str {
    match switch {
        FirewallSwitch::BlockAll => "Block all incoming",
        FirewallSwitch::Stealth => "Stealth mode",
    }
}

/// What happens with traffic that no rule names. `None`: this firewall states nothing about it.
pub(super) fn defaults(source: &FirewallSource) -> Option<String> {
    let says = |action: &Reading<Option<RuleAction>>| match action {
        Reading::Available(Some(RuleAction::Allow)) => "allow",
        Reading::Available(Some(RuleAction::Block)) => "block",
        Reading::Available(None) => "not stated",
        Reading::Unavailable(_) => "not known",
    };
    let (incoming, outgoing) = (&source.default_in, &source.default_out);
    let stated = [incoming, outgoing].iter().any(|d| **d != Reading::Available(None));
    stated.then(|| {
        format!(
            "Default for incoming traffic: {}. For outgoing traffic: {}.",
            says(incoming),
            says(outgoing)
        )
    })
}

/// Why something above the rules is not known, each reason once with everything that it is for.
pub(super) fn reasons(source: &FirewallSource) -> Vec<String> {
    let why = |what: &'static str, why: Option<&String>| why.map(|why| (what, why.clone()));
    let state = |on: &Reading<bool>| on.unavailable_reason().map(String::from);
    let default = |action: &Reading<Option<RuleAction>>| action.unavailable_reason().map(String::from);
    let all = source.states.iter().map(|s| (state_of(s.profile), state(&s.enabled)));
    let all = all.chain(source.switches.iter().map(|(switch, on)| (what(*switch), state(on))));
    let all = all.chain([
        ("Default for incoming traffic", default(&source.default_in)),
        ("Default for outgoing traffic", default(&source.default_out)),
    ]);
    let mut said: Vec<(Vec<&'static str>, String)> = Vec::new();
    for (what, reason) in all.filter_map(|(what, reason)| why(what, reason.as_ref())) {
        match said.iter_mut().find(|(_, known)| *known == reason) {
            Some((whats, _)) => whats.push(what),
            None => said.push((vec![what], reason)),
        }
    }
    said.into_iter()
        .map(|(whats, reason)| format!("Not known: {}. {reason}", whats.join(", ")))
        .collect()
}

/// How many rules there are, and how many of them are shown.
pub(super) fn how_many(source: &FirewallSource, region: &Region) -> String {
    let all = count(source.rule_count.into(), "rule", "rules", region);
    if source.rules_hidden {
        format!("{all}. Only the owner of this computer or an administrator sees them.")
    } else if source.truncated > 0 {
        let shown = region.number(source.rules.len() as f64, 0);
        format!("Showing {shown} of {all}.")
    } else {
        format!("{all}.")
    }
}

/// A rule, a cell for each column of the page.
pub(super) fn line(rule: &FirewallRule) -> Line {
    let one = |said: &'static str| words(said);
    vec![
        words(rule.name.clone()),
        known(&rule.direction, |d| match d {
            RuleDirection::In => one("Incoming"),
            RuleDirection::Out => one("Outgoing"),
            RuleDirection::Any => one("Both"),
        }),
        known(&rule.action, |a| match a {
            RuleAction::Allow => one("Allow"),
            RuleAction::Block => marked("Block", Tone::Warning),
        }),
        known(&rule.enabled, |on| one(if *on { "Yes" } else { "No" })),
        program(rule),
        ports(rule),
        known(&rule.addresses, |a| words(a.clone().unwrap_or_else(|| "Any".into()))),
        known(&rule.profile, |p| one(networks(*p))),
    ]
}

fn known<T>(reading: &Reading<T>, says: impl FnOnce(&T) -> Cell) -> Cell {
    match reading {
        Reading::Available(value) => says(value),
        Reading::Unavailable(why) => not_known(why),
    }
}

fn not_known(why: &str) -> Cell {
    short(Short::NotKnown(why.to_owned().into()))
}

/// A rule without a program can still hold for one service only.
fn program(rule: &FirewallRule) -> Cell {
    known(&rule.program, |program| match (program, &rule.service) {
        (Some(path), _) => file(path),
        (None, Reading::Available(None)) => words("Any"),
        (None, Reading::Available(Some(service))) => words(format!("The service {service}")),
        (None, Reading::Unavailable(why)) => not_known(why),
    })
}

/// "443 (TCP)": a rule for one protocol is not for every port.
fn ports(rule: &FirewallRule) -> Cell {
    known(&rule.ports, |ports| {
        let ports = ports.as_deref().unwrap_or("Any");
        words(match &rule.protocol {
            Reading::Available(None) => ports.into(),
            Reading::Available(Some(protocol)) => format!("{ports} ({})", protocol.to_uppercase()),
            Reading::Unavailable(_) => format!("{ports} (protocol not known)"),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::extras::tests::{british, plain};
    use dyno_core::firewall::ProfileState;

    const WHY: &str = "Windows did not answer.";

    fn unknown<T>() -> Reading<T> {
        Reading::Unavailable(WHY.into())
    }

    fn says(rule: &FirewallRule) -> String {
        let cells: Vec<_> = line(rule).iter().map(|c| c.says().to_string()).collect();
        cells.join(" | ")
    }

    fn windows() -> FirewallSource {
        let state = |profile, enabled| ProfileState { profile, enabled };
        FirewallSource {
            states: vec![
                state(FirewallProfile::Domain, Reading::Available(true)),
                state(FirewallProfile::Private, Reading::Available(false)),
                state(FirewallProfile::Public, unknown()),
            ],
            default_in: Reading::Available(Some(RuleAction::Block)),
            default_out: unknown(),
            ..FirewallSource::new(RuleSource::WindowsFirewall)
        }
    }

    #[test]
    fn a_state_that_could_not_be_read_is_not_off() {
        let says = [
            ("Domain networks: On".to_string(), Tone::Good),
            ("Private networks: Off".into(), Tone::Warning),
            ("Public networks: Not known".into(), Tone::Info),
        ];
        assert_eq!(states(&windows()), says);
        assert_eq!(
            defaults(&windows()).unwrap(),
            "Default for incoming traffic: block. For outgoing traffic: not known."
        );
        assert_eq!(
            reasons(&windows()),
            ["Not known: Public networks, Default for outgoing traffic. Windows did not answer."]
        );
        let mac = FirewallSource {
            states: vec![ProfileState {
                profile: FirewallProfile::All,
                enabled: Reading::Available(false),
            }],
            switches: vec![
                (FirewallSwitch::BlockAll, unknown()),
                (FirewallSwitch::Stealth, Reading::Available(false)),
            ],
            ..FirewallSource::new(RuleSource::ApplicationFirewall)
        };
        let says = [
            ("Firewall: Off".to_string(), Tone::Warning),
            ("Block all incoming: Not known".into(), Tone::Info),
            ("Stealth mode: Off".into(), Tone::Info),
        ];
        assert_eq!(states(&mac), says);
        assert_eq!(defaults(&mac), None, "it states none");
        assert_eq!(reasons(&FirewallSource::new(RuleSource::Pf)), [""; 0]);
    }

    #[test]
    fn a_rule_whose_program_is_not_known_is_not_for_every_program() {
        let rule = || FirewallRule::new(RuleSource::WindowsFirewall, "Made up", RuleDirection::In, RuleAction::Allow);
        assert_eq!(says(&rule()), "Made up | Incoming | Allow | Yes | Any | Any | Any | All networks");
        let unknown = FirewallRule {
            direction: unknown(),
            action: unknown(),
            enabled: unknown(),
            program: unknown(),
            ports: unknown(),
            addresses: unknown(),
            profile: unknown(),
            ..rule()
        };
        let cells = line(&unknown);
        assert!(cells[1..].iter().all(|c| *c == not_known(WHY)), "{cells:?}");
        let narrow = FirewallRule {
            direction: Reading::Available(RuleDirection::Any),
            action: Reading::Available(RuleAction::Block),
            enabled: Reading::Available(false),
            program: Reading::Available(Some(r"C:\made up\player.exe".into())),
            ports: Reading::Available(Some("443".into())),
            protocol: Reading::Available(Some("tcp".into())),
            addresses: Reading::Available(Some("LocalSubnet".into())),
            profile: Reading::Available(FirewallProfile::Private),
            ..rule()
        };
        assert_eq!(
            says(&narrow),
            r"Made up | Both | Block | No | C:\made up\player.exe | 443 (TCP) | LocalSubnet | Private networks"
        );
    }

    /// Without this a rule looks wider than it is.
    #[test]
    fn a_service_and_a_protocol_narrow_a_rule_too() {
        let rule = || FirewallRule::new(RuleSource::WindowsFirewall, "Made up", RuleDirection::In, RuleAction::Allow);
        let service = |service| program(&FirewallRule { service, ..rule() });
        assert_eq!(service(Reading::Available(Some("Spooler".into()))).says(), "The service Spooler");
        assert_eq!(service(unknown()), not_known(WHY));
        let protocol = |protocol| ports(&FirewallRule { protocol, ..rule() });
        assert_eq!(protocol(Reading::Available(Some("icmp".into()))).says(), "Any (ICMP)");
        assert_eq!(protocol(unknown()).says(), "Any (protocol not known)");
    }

    #[test]
    fn counted_only_says_who_sees_the_rules() {
        let says = |rules, all, truncated, rules_hidden| {
            let rule = FirewallRule::new(RuleSource::Pf, "Made up", RuleDirection::In, RuleAction::Allow);
            let source = FirewallSource {
                rules: vec![rule; rules],
                rule_count: all,
                truncated,
                rules_hidden,
                ..FirewallSource::new(RuleSource::Pf)
            };
            plain(&how_many(&source, &british()))
        };
        assert_eq!(says(1, 1, 0, false), "1 rule.");
        assert_eq!(says(2, 5120, 5118, false), "Showing 2 of 5,120 rules.");
        assert_eq!(
            says(0, 12, 0, true),
            "12 rules. Only the owner of this computer or an administrator sees them."
        );
    }

    #[test]
    fn a_firewall_that_nobody_read_has_no_states() {
        let source = FirewallSource::new(RuleSource::Nftables);
        for (via, read) in [
            (ReadVia::Local, true),
            (ReadVia::Helper, true),
            (ReadVia::needs_admin("why"), false),
            (ReadVia::unavailable("why"), false),
        ] {
            assert_eq!(was_read(&source.clone().with_via(via.clone())), read, "{via:?}");
        }
    }
}
