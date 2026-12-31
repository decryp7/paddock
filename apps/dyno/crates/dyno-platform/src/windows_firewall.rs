//! Windows Defender Firewall for the agent (ADR 0027 WP-9, ADR 0031 section 4): the pure assembly of a [`FirewallSource`] from what
//! `INetFwPolicy2` reports, behind a port so tests use invented records. The COM adapter is `windows::firewall_com`. Needs no
//! rights and works in every logon type (WP-0: a standard user read 3 profiles and 494 rules; the CIM cmdlets fail over SSH).

use crate::parse::firewall::{map_windows_rule, RawWinRule};
use crate::parse::win_indirect::{Field, IndirectLoader, IndirectNames, ReadStats};
use dyno_core::firewall::{
    FirewallProfile, FirewallReader, FirewallSource, FirewallSwitch, ProfileState, RuleAction, RuleSource, MAX_FIREWALL_RULES,
};
use dyno_core::metrics::Reading;
use dyno_core::ports::PlatformError;
use paddock_jobs::time::Clock;
use std::sync::Arc;

/// One profile as `INetFwPolicy2` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinProfile {
    /// Domain, private or public.
    pub profile: FirewallProfile,
    /// `FirewallEnabled`.
    pub enabled: Reading<bool>,
    /// `BlockAllInboundTraffic`.
    pub block_all_inbound: Reading<bool>,
    /// `DefaultInboundAction`.
    pub default_in: Reading<RuleAction>,
    /// `DefaultOutboundAction`.
    pub default_out: Reading<RuleAction>,
    /// Whether the profile is active now (`CurrentProfileTypes`).
    pub current: Reading<bool>,
}

/// The rules read, and how many there are in all.
#[derive(Debug, Clone, Default)]
pub struct WinRules {
    /// At most [`MAX_FIREWALL_RULES`] rules.
    pub rules: Vec<RawWinRule>,
    /// `INetFwRules.Count`.
    pub total: u32,
    /// Why the list or its count may be short of what Windows has, beyond the cap; `None`: every rule was read.
    pub incomplete: Option<String>,
}

/// What the reader needs from COM.
pub trait WinFirewallPort: Send + Sync {
    /// The three profiles, and every rule up to the cap.
    fn read(&self) -> Result<(Vec<WinProfile>, WinRules), PlatformError>;
}

/// Whether an enabled profile blocks all incoming traffic. One that certainly does settles it; one that cannot be ruled out makes
/// the answer not known.
fn blocks_all(profiles: &[WinProfile]) -> Reading<bool> {
    let mut unknown = None;
    for p in profiles {
        match (&p.enabled, &p.block_all_inbound) {
            (Reading::Available(true), Reading::Available(true)) => return Reading::Available(true),
            (Reading::Available(false), _) | (_, Reading::Available(false)) => {}
            (Reading::Unavailable(why), _) | (_, Reading::Unavailable(why)) => unknown = unknown.or(Some(why)),
        }
    }
    match unknown {
        Some(why) => Reading::unavailable(why.as_str()),
        None => Reading::Available(false),
    }
}

/// The default policies `(incoming, outgoing)`: those of the active profile, else of the first. When Windows would not say which
/// profile is active, they are not known.
fn defaults(profiles: &[WinProfile]) -> (Reading<Option<RuleAction>>, Reading<Option<RuleAction>>) {
    if let Some(why) = profiles.iter().find_map(|p| p.current.unavailable_reason()) {
        return (Reading::unavailable(why), Reading::unavailable(why));
    }
    match profiles.iter().find(|p| p.current.value() == Some(&true)).or(profiles.first()) {
        Some(p) => (p.default_in.clone().map(Some), p.default_out.clone().map(Some)),
        None => (Reading::Available(None), Reading::Available(None)),
    }
}

/// Builds the source: state per profile, `BlockAll` when an enabled profile blocks all inbound traffic, defaults from the active
/// profile (else the first), and the rules in the one model.
pub fn assemble(profiles: &[WinProfile], rules: &WinRules) -> FirewallSource {
    let mut v = FirewallSource::new(RuleSource::WindowsFirewall);
    v.states = profiles
        .iter()
        .map(|p| ProfileState {
            profile: p.profile,
            enabled: p.enabled.clone(),
        })
        .collect();
    v.switches.push((FirewallSwitch::BlockAll, blocks_all(profiles)));
    (v.default_in, v.default_out) = defaults(profiles);
    v.note = rules
        .incomplete
        .as_ref()
        .map(|why| format!("Not every rule could be read, so the list is incomplete. {why}"));
    let mapped: Vec<_> = rules.rules.iter().take(MAX_FIREWALL_RULES).map(map_windows_rule).collect();
    let mut v = v.with_rules(mapped);
    v.rule_count = rules.total.max(v.rule_count);
    v.truncated = v.rule_count.saturating_sub(u32::try_from(v.rules.len()).unwrap_or(u32::MAX));
    v
}

/// Reads Windows Defender Firewall through a [`WinFirewallPort`]. Rule names and groups that Windows stores as indirect strings
/// (`@{...}`, `@file.dll,-id`) are resolved once each, within a budget, and read as a fallback when that fails.
pub struct WindowsFirewallReader<P: WinFirewallPort> {
    port: P,
    names: IndirectNames,
    clock: Arc<dyn Clock>,
}

impl<P: WinFirewallPort> WindowsFirewallReader<P> {
    /// A reader over `port` that resolves indirect names with `loader`, timed by `clock`.
    pub fn new(port: P, loader: Box<dyn IndirectLoader>, clock: Arc<dyn Clock>) -> Self {
        WindowsFirewallReader {
            port,
            names: IndirectNames::new(loader, clock.clone()),
            clock,
        }
    }

    fn readable(&self, mut rules: WinRules) -> (WinRules, ReadStats) {
        let mut budget = self.names.budget();
        for r in &mut rules.rules {
            if let Reading::Available(n) = &mut r.name {
                *n = self.names.name(n, Field::Name, &mut budget);
            }
            if let Reading::Available(g) = &mut r.group {
                if !g.is_empty() {
                    *g = self.names.name(g, Field::Group, &mut budget);
                }
            }
        }
        let stats = budget.stats().clone();
        (rules, stats)
    }
}

impl<P: WinFirewallPort> FirewallReader for WindowsFirewallReader<P> {
    fn read(&self) -> Result<FirewallSource, PlatformError> {
        let started = self.clock.monotonic();
        let (profiles, rules) = self.port.read()?;
        let read_ms = self.clock.monotonic().saturating_sub(started).as_millis() as u64;
        let named = self.clock.monotonic();
        let (rules, names) = self.readable(rules);
        let names_ms = self.clock.monotonic().saturating_sub(named).as_millis() as u64;
        let v = assemble(&profiles, &rules);
        log::info!(Profiles = v.states.len(), Rules = v.rule_count, Truncated = v.truncated, ReadMs = read_ms; "Windows firewall read");
        if names.resolved + names.fallbacks > 0 {
            let first_error = names.first_error.as_deref().unwrap_or("none");
            log::info!(
                Resolved = names.resolved,
                Fallbacks = names.fallbacks,
                OverBudget = names.over_budget,
                TimedOut = names.timed_out,
                Lookups = names.lookups,
                FirstError = first_error,
                Ms = names_ms,
                Cached = self.names.cached();
                "Firewall rule names resolved"
            );
            if names.over_budget > 0 {
                log::warn!(OverBudget = names.over_budget, Ms = names_ms; "The name budget ran out; the rest show a fallback until the next read");
            }
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::firewall::fixtures::win_rule;
    use crate::parse::win_indirect::{Loaded, NoLoader};
    use paddock_jobs::time::FakeClock;

    fn profile(p: FirewallProfile, enabled: bool, current: bool) -> WinProfile {
        WinProfile {
            profile: p,
            enabled: Reading::Available(enabled),
            block_all_inbound: Reading::Available(false),
            default_in: Reading::Available(RuleAction::Block),
            default_out: Reading::Available(RuleAction::Allow),
            current: Reading::Available(current),
        }
    }

    fn unread<T>() -> Reading<T> {
        Reading::unavailable("no answer")
    }

    struct Fake(Result<(Vec<WinProfile>, WinRules), PlatformError>);
    impl WinFirewallPort for Fake {
        fn read(&self) -> Result<(Vec<WinProfile>, WinRules), PlatformError> {
            self.0.clone()
        }
    }

    #[test]
    fn profiles_defaults_switches_and_counts_come_through() {
        let mut public = profile(FirewallProfile::Public, true, true);
        public.block_all_inbound = Reading::Available(true);
        public.default_out = Reading::Available(RuleAction::Block);
        let profiles = [
            profile(FirewallProfile::Domain, false, false),
            profile(FirewallProfile::Private, true, false),
            public,
        ];
        let rules = WinRules {
            rules: vec![win_rule("a"), win_rule("b")],
            total: 7,
            incomplete: None,
        };
        let v = assemble(&profiles, &rules);
        assert_eq!(
            v.states.iter().map(|s| s.enabled.value().copied()).collect::<Vec<_>>(),
            [Some(false), Some(true), Some(true)]
        );
        assert_eq!(v.switches, [(FirewallSwitch::BlockAll, Reading::Available(true))]);
        assert_eq!(
            (&v.default_in, &v.default_out),
            (
                &Reading::Available(Some(RuleAction::Block)),
                &Reading::Available(Some(RuleAction::Block))
            ),
            "from the active profile"
        );
        assert_eq!((v.rules.len(), v.rule_count, v.truncated), (2, 7, 5));
    }

    #[test]
    fn a_disabled_profile_does_not_set_block_all_and_no_profiles_is_still_a_source() {
        let mut off = profile(FirewallProfile::Public, false, false);
        off.block_all_inbound = Reading::Available(true);
        assert_eq!(
            assemble(&[off], &WinRules::default()).switches,
            [(FirewallSwitch::BlockAll, Reading::Available(false))]
        );
        let v = assemble(&[], &WinRules::default());
        assert_eq!((v.states.len(), v.default_in), (0, Reading::Available(None)));
    }

    /// Reading failed: which answer. Never "off", and never the usual defaults.
    #[test]
    fn what_windows_would_not_say_about_a_profile_is_not_known() {
        let on = || profile(FirewallProfile::Public, true, true);
        let of = |spoil: fn(&mut WinProfile)| {
            let mut p = on();
            spoil(&mut p);
            assemble(&[p], &WinRules::default())
        };
        assert_eq!(of(|p| p.enabled = unread()).states[0].enabled, unread());
        assert_eq!(of(|p| p.default_in = unread()).default_in, unread());
        assert_eq!(
            of(|p| p.default_in = unread()).default_out,
            Reading::Available(Some(RuleAction::Allow)),
            "the other one was read"
        );
        assert_eq!(of(|p| p.default_out = unread()).default_out, unread());
        let nobody = of(|p| p.current = unread());
        assert_eq!((nobody.default_in, nobody.default_out), (unread(), unread()));
    }

    #[test]
    fn block_all_is_known_only_when_no_profile_leaves_it_open() {
        let (yes, no) = (Reading::Available(true), Reading::Available(false));
        // (enabled, blocks all) of the first profile; the second is on and blocks nothing.
        for (enabled, blocks, answer) in [
            (&yes, &yes, &yes),
            (&yes, &no, &no),
            (&no, &yes, &no),
            (&unread(), &yes, &unread()),
            (&unread(), &no, &no),
            (&yes, &unread(), &unread()),
            (&no, &unread(), &no),
            (&unread(), &unread(), &unread()),
        ] {
            let mut p = profile(FirewallProfile::Domain, true, false);
            (p.enabled, p.block_all_inbound) = (enabled.clone(), blocks.clone());
            assert_eq!(
                &blocks_all(&[p, profile(FirewallProfile::Public, true, true)]),
                answer,
                "{enabled:?} {blocks:?}"
            );
        }
        let mut sure = profile(FirewallProfile::Public, true, true);
        sure.block_all_inbound = yes.clone();
        let mut open = sure.clone();
        open.enabled = unread();
        assert_eq!(blocks_all(&[open, sure]), yes, "one that certainly blocks settles it");
    }

    #[test]
    fn a_list_that_broke_off_says_so() {
        let broken = WinRules {
            rules: vec![win_rule("a")],
            total: 1,
            incomplete: Some("no answer".into()),
        };
        let v = assemble(&[], &broken);
        assert_eq!(v.rules.len(), 1);
        assert_eq!(
            v.note.as_deref(),
            Some("Not every rule could be read, so the list is incomplete. no answer")
        );
        assert_eq!(assemble(&[], &WinRules::default()).note, None);
    }

    fn reader(port: Fake) -> WindowsFirewallReader<Fake> {
        WindowsFirewallReader::new(port, Box::new(NoLoader), Arc::new(FakeClock::new()))
    }

    #[test]
    fn the_reader_passes_errors_on() {
        let ok = reader(Fake(Ok((vec![profile(FirewallProfile::Public, true, true)], WinRules::default()))));
        assert_eq!(ok.read().unwrap().states.len(), 1);
        let down = reader(Fake(Err(PlatformError::Failed("COM said no".into()))));
        assert!(matches!(down.read(), Err(PlatformError::Failed(m)) if m == "COM said no"));
    }

    struct Resolves;
    impl IndirectLoader for Resolves {
        fn load(&self, s: &str) -> Loaded {
            if s.contains("OOBE") {
                Loaded::Text("Out of box experience".into())
            } else {
                Loaded::Unresolvable("0x80070002".into())
            }
        }
    }

    #[test]
    fn indirect_names_and_groups_are_readable_and_the_list_never_fails() {
        let rule = |name: &str, group: Option<&str>| RawWinRule {
            group: Reading::Available(group.unwrap_or_default().into()),
            ..win_rule(name)
        };
        let rules = WinRules {
            rules: vec![
                rule(
                    "@{MicrosoftWindows.Client.OOBE_1000.1_x64__cw5n1h2txyewy?ms-resource://X/Resources/N}",
                    Some("@FirewallAPI.dll,-23255"),
                ),
                rule("@{Contoso.Notes_1.2_x64__abc?ms-resource://Contoso.Notes/Resources/N}", None),
                rule("Core Networking", Some("Core Networking")),
            ],
            total: 3,
            incomplete: None,
        };
        let r = WindowsFirewallReader::new(Fake(Ok((vec![], rules))), Box::new(Resolves), Arc::new(FakeClock::new()));
        let v = r.read().unwrap();
        let names: Vec<_> = v.rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Out of box experience", "Contoso Notes (app rule)", "Core Networking"]);
        let groups: Vec<_> = v.rules.iter().map(|r| r.group.value().unwrap().as_deref()).collect();
        assert_eq!(
            groups,
            [Some("Windows rule group (Firewall API 23255)"), None, Some("Core Networking")]
        );
        assert!(v.rules.iter().all(|r| !r.name.contains("@{")));
    }
}
