//! What the page says about a firewall. What could not be read is "not known", with the reason: never off, allowed or "any".

use crate::pages::lines::{file, marked, short, words, Cell, Line};
use crate::pages::parts::Tone;
use crate::pages::words::{count, list, Short};
use dyno_core::firewall::{
    FirewallProfile, FirewallRule, FirewallSource, FirewallSwitch, LeftOut, Networks, RuleAction, RuleDirection, RuleLimit, RuleSource,
};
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

/// Every kind of network that a rule holds in.
fn networks(of: Networks) -> String {
    if of == Networks::ALL {
        return "All networks".into();
    }
    let kinds = [("domain", of.domain), ("private", of.private), ("public", of.public)];
    let kinds: Vec<_> = kinds.iter().filter(|(_, on)| *on).map(|(kind, _)| *kind).collect();
    if kinds.is_empty() {
        return "No network".into();
    }
    let said = format!("{} networks", list(&kinds));
    said[..1].to_uppercase() + &said[1..]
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
        FirewallProfile::Domain => "Domain networks",
        FirewallProfile::Private => "Private networks",
        FirewallProfile::Public => "Public networks",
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

/// How many rules there are and how many of them are shown, and a line for those that nobody can show.
pub(super) fn how_many(source: &FirewallSource, region: &Region) -> Vec<String> {
    let rules = |n: u32| count(n.into(), "rule", "rules", region);
    let listed = source.rules.value().map(|rules| u32::try_from(rules.len()).unwrap_or(u32::MAX));
    let first = match (listed, &source.rule_count) {
        (_, Reading::Available(0)) if !source.left_out.is_empty() => "No rule that Dyno can show.".into(),
        (Some(listed), Reading::Available(all)) if listed < *all => {
            format!("Showing {} of {}.", region.number(f64::from(listed), 0), rules(*all))
        }
        (Some(_), Reading::Available(all)) | (None, Reading::Available(all @ 0)) => format!("{}.", rules(*all)),
        (None, Reading::Available(all)) => {
            let why = source.rules.unavailable_reason().unwrap_or_default();
            format!("{}. {why}", rules(*all))
        }
        (Some(listed), Reading::Unavailable(why)) => format!("At least {}. How many there are is not known. {why}", rules(listed)),
        (None, Reading::Unavailable(why)) => {
            format!("The rules are not known. {}", source.rules.unavailable_reason().unwrap_or(why))
        }
    };
    let rest = source.left_out.iter().map(|LeftOut { count: n, why }| match n {
        Some(1) => format!("1 more rule is not listed. {why}"),
        Some(n) => format!("{} are not listed. {why}", count((*n).into(), "more rule", "more rules", region)),
        None => format!("The list may not be complete. {why}"),
    });
    std::iter::once(first).chain(rest).collect()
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
        known(&rule.networks, |of| words(networks(*of))),
        known(&rule.limits, |all| match all[..] {
            [] => short(Short::Nothing),
            _ => words(all.iter().map(limit).collect::<Vec<_>>().join("; ")),
        }),
    ]
}

/// What a rule asks for that has no column of its own.
fn limit(of: &RuleLimit) -> String {
    match of {
        RuleLimit::Account(who) => format!("programs of the account {who}"),
        RuleLimit::LocalAddresses(which) => format!("this computer's addresses {which}"),
        RuleLimit::InterfaceTypes(which) => format!("connections of the type {which}"),
        RuleLimit::Interfaces => "some network connections of this computer".into(),
        RuleLimit::IcmpTypes(which) => format!("ICMP messages of the type {which}"),
        RuleLimit::Identity => "accounts or computers that say who they are".into(),
        RuleLimit::LocalAccounts => "some accounts of this computer".into(),
    }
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

/// A rule can hold for one app package or one service only, also of a program that runs many.
fn program(rule: &FirewallRule) -> Cell {
    let names_none = rule.program == Reading::Available(None) && rule.service == Reading::Available(None);
    match &rule.package {
        Reading::Available(None) => {}
        Reading::Available(Some(id)) if names_none => return words(format!("One Windows app ({id})")),
        Reading::Unavailable(why) if names_none => return not_known(why),
        Reading::Available(Some(id)) => return words(format!("{}, only in the Windows app {id}", program_or_service(rule).says())),
        Reading::Unavailable(_) => return words(format!("{} (Windows app not known)", program_or_service(rule).says())),
    }
    program_or_service(rule)
}

fn program_or_service(rule: &FirewallRule) -> Cell {
    known(&rule.program, |program| match (program, &rule.service) {
        (Some(path), Reading::Available(None)) => file(path),
        (Some(path), Reading::Available(Some(service))) => words(format!("The service {service} in {path}")),
        (Some(path), Reading::Unavailable(_)) => words(format!("{path} (service not known)")),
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
        assert_eq!(
            says(&rule()),
            "Made up | Incoming | Allow | Yes | Any | Any | Any | All networks | –"
        );
        let unknown = FirewallRule {
            direction: unknown(),
            action: unknown(),
            enabled: unknown(),
            program: unknown(),
            ports: unknown(),
            addresses: unknown(),
            networks: unknown(),
            limits: unknown(),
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
            networks: Reading::Available(Networks {
                public: false,
                ..Networks::ALL
            }),
            ..rule()
        };
        assert_eq!(
            says(&narrow),
            r"Made up | Both | Block | No | C:\made up\player.exe | 443 (TCP) | LocalSubnet | Domain and private networks | –"
        );
    }

    /// Without this a rule looks wider than it is.
    #[test]
    fn a_service_and_a_protocol_narrow_a_rule_too() {
        let rule = || FirewallRule::new(RuleSource::WindowsFirewall, "Made up", RuleDirection::In, RuleAction::Allow);
        let service = |service| program(&FirewallRule { service, ..rule() });
        assert_eq!(service(Reading::Available(Some("Spooler".into()))).says(), "The service Spooler");
        assert_eq!(service(unknown()), not_known(WHY));
        let host = r"C:\made up\svchost.exe";
        let of_a_program = |service| {
            let program = Reading::Available(Some(host.to_string()));
            super::program(&FirewallRule {
                service,
                program,
                ..rule()
            })
        };
        assert_eq!(
            of_a_program(Reading::Available(Some("Spooler".into()))).says(),
            r"The service Spooler in C:\made up\svchost.exe"
        );
        assert_eq!(of_a_program(unknown()).says(), r"C:\made up\svchost.exe (service not known)");
        assert_eq!(of_a_program(Reading::Available(None)).says(), host);
        let protocol = |protocol| ports(&FirewallRule { protocol, ..rule() });
        assert_eq!(protocol(Reading::Available(Some("icmp".into()))).says(), "Any (ICMP)");
        assert_eq!(protocol(unknown()).says(), "Any (protocol not known)");
    }

    /// Windows makes rules for its Store apps that name no program.
    #[test]
    fn a_rule_for_one_app_is_not_for_every_program() {
        let of = |package, path: Option<&str>| {
            let program = Reading::Available(path.map(String::from));
            let rule = FirewallRule::new(RuleSource::WindowsFirewall, "Made up", RuleDirection::In, RuleAction::Allow);
            super::program(&FirewallRule { package, program, ..rule })
        };
        let app = || Reading::Available(Some("S-1-15-2-7".to_string()));
        assert_eq!(of(app(), None).says(), "One Windows app (S-1-15-2-7)");
        assert_eq!(of(unknown(), None), not_known(WHY));
        assert_eq!(of(app(), Some("a.exe")).says(), "a.exe, only in the Windows app S-1-15-2-7");
        assert_eq!(of(unknown(), Some("a.exe")).says(), "a.exe (Windows app not known)");
    }

    #[test]
    fn a_rule_names_every_other_limit() {
        let rule = FirewallRule {
            limits: Reading::Available(vec![RuleLimit::InterfaceTypes("Wireless".into()), RuleLimit::Interfaces]),
            ..FirewallRule::new(RuleSource::WindowsFirewall, "Made up", RuleDirection::In, RuleAction::Allow)
        };
        assert!(says(&rule).ends_with(" | connections of the type Wireless; some network connections of this computer"));
    }

    /// All three kinds for a rule that holds in two would be too much, the first of them alone too little.
    #[test]
    fn a_rule_names_every_kind_of_network_it_holds_in() {
        for (domain, private, public, says) in [
            (true, false, false, "Domain networks"),
            (false, true, false, "Private networks"),
            (true, true, false, "Domain and private networks"),
            (false, false, true, "Public networks"),
            (true, false, true, "Domain and public networks"),
            (false, true, true, "Private and public networks"),
            (true, true, true, "All networks"),
            (false, false, false, "No network"),
        ] {
            assert_eq!(networks(Networks { domain, private, public }), says);
        }
    }

    #[test]
    fn counted_only_says_who_sees_the_rules() {
        let (some, all) = (Reading::Available, |n: u32| Reading::Available(n));
        let rule = FirewallRule::new(RuleSource::Pf, "Made up", RuleDirection::In, RuleAction::Allow);
        let says = |rules: Reading<usize>, rule_count: Reading<u32>, left_out: &[(Option<u32>, &str)]| {
            let source = FirewallSource {
                rules: rules.map(|n| vec![rule.clone(); n]),
                rule_count,
                left_out: left_out
                    .iter()
                    .map(|(count, why)| LeftOut {
                        count: *count,
                        why: (*why).into(),
                    })
                    .collect(),
                ..FirewallSource::new(RuleSource::Pf)
            };
            plain(&how_many(&source, &british()).join(" | "))
        };
        assert_eq!(says(some(0), all(0), &[]), "0 rules.");
        assert_eq!(says(some(1), all(1), &[]), "1 rule.");
        assert_eq!(says(some(2), all(5120), &[]), "Showing 2 of 5,120 rules.");
        assert_eq!(says(Reading::unavailable("Not for you."), all(12), &[]), "12 rules. Not for you.");
        // What nobody could read is no number, and no "0 rules" either.
        assert_eq!(says(unknown(), unknown(), &[]), "The rules are not known. Windows did not answer.");
        assert_eq!(
            says(some(2), unknown(), &[(None, "It broke off.")]),
            "At least 2 rules. How many there are is not known. Windows did not answer. | The list may not be complete. It broke off."
        );
        assert_eq!(
            says(some(12), all(12), &[(Some(3), "Not understood."), (Some(1), "Not said.")]),
            "12 rules. | 3 more rules are not listed. Not understood. | 1 more rule is not listed. Not said."
        );
        assert_eq!(
            says(some(0), all(0), &[(Some(3), "Not understood.")]),
            "No rule that Dyno can show. | 3 more rules are not listed. Not understood."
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
