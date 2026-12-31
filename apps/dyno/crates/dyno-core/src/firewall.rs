//! One model of a firewall for every OS (ADR 0027 WP-9): per-profile state, default policies, and bounded rules with a direction,
//! an action, a program, ports, addresses, a profile, whether the rule is on, and where it came from. The OS readers (the
//! agent's Windows and macOS Application Firewall readers, the helper's `pf` and `nft` readers) all produce a [`FirewallSource`].
//!
//! What a reader could not find out is [`Reading::Unavailable`] with the reason, never "off", "allow" or "names none": a wrong
//! word about a firewall can do harm. `Reading<Option<T>>` tells three things apart: a value, none, and not known.

use crate::helper_policy::Access;
use crate::metrics::Reading;
use crate::ports::PlatformError;
use serde::{Deserialize, Serialize};

/// The most rules one view carries.
pub const MAX_FIREWALL_RULES: usize = 4_096;
/// The longest text field of a rule.
pub const MAX_RULE_TEXT: usize = 256;

/// Which way a rule filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleDirection {
    /// Incoming connections.
    In,
    /// Outgoing connections.
    Out,
    /// Both, or forwarded traffic.
    Any,
}

/// What a rule does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleAction {
    /// Lets the traffic through.
    Allow,
    /// Stops it (block, drop or reject).
    Block,
}

/// A Windows network profile; every other firewall has one profile, [`FirewallProfile::All`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallProfile {
    /// Domain networks.
    Domain,
    /// Private networks.
    Private,
    /// Public networks.
    Public,
    /// Every profile.
    All,
}

/// Where a rule came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleSource {
    /// Windows Defender Firewall (`INetFwPolicy2`).
    WindowsFirewall,
    /// The macOS Application Firewall (`socketfilterfw`).
    ApplicationFirewall,
    /// macOS `pf`.
    Pf,
    /// Linux nftables.
    Nftables,
}

/// One firewall rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRule {
    /// A name for the list: the rule's own name, or its place in the rule set.
    pub name: String,
    /// The direction.
    pub direction: Reading<RuleDirection>,
    /// The action.
    pub action: Reading<RuleAction>,
    /// Whether the rule is switched on.
    pub enabled: Reading<bool>,
    /// The program it names; `None`: it holds for every program.
    pub program: Reading<Option<String>>,
    /// The ports it names, as the firewall prints them; `None`: every port.
    pub ports: Reading<Option<String>>,
    /// The addresses it names, as the firewall prints them; `None`: every address.
    pub addresses: Reading<Option<String>>,
    /// The profile.
    pub profile: Reading<FirewallProfile>,
    /// Where it came from.
    pub source: RuleSource,
    /// The rule group (Windows `Grouping`, for example "Core Networking"); `None`: it is in none.
    pub group: Reading<Option<String>>,
    /// The Windows service the rule applies to; `None`: it names none.
    pub service: Reading<Option<String>>,
    /// The protocol as the firewall prints it (`tcp`, `udp`, `icmp`, a number); `None`: every protocol.
    pub protocol: Reading<Option<String>>,
}

impl FirewallRule {
    /// A rule that is switched on, holds everywhere and names nothing: a reader puts in what its rule narrows.
    pub fn new(source: RuleSource, name: impl Into<String>, direction: RuleDirection, action: RuleAction) -> FirewallRule {
        let none = || Reading::Available(None);
        FirewallRule {
            name: name.into(),
            direction: Reading::Available(direction),
            action: Reading::Available(action),
            enabled: Reading::Available(true),
            program: none(),
            ports: none(),
            addresses: none(),
            profile: Reading::Available(FirewallProfile::All),
            source,
            group: none(),
            service: none(),
            protocol: none(),
        }
    }
}

/// Whether the firewall is on for one profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileState {
    /// The profile.
    pub profile: FirewallProfile,
    /// Whether the firewall is on for it.
    pub enabled: Reading<bool>,
}

/// A switch some firewalls have besides rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FirewallSwitch {
    /// Block all incoming connections (macOS).
    BlockAll,
    /// Do not answer probes (macOS stealth mode).
    Stealth,
}

/// One firewall as one reader reports it (ADR 0031 section 4: a view has one source per reader).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallSource {
    /// Where the data came from.
    pub source: RuleSource,
    /// On or off per profile.
    pub states: Vec<ProfileState>,
    /// Extra switches that are on or off.
    pub switches: Vec<(FirewallSwitch, Reading<bool>)>,
    /// The default policy for incoming traffic; `None`: this firewall states none.
    pub default_in: Reading<Option<RuleAction>>,
    /// The default policy for outgoing traffic; `None`: this firewall states none.
    pub default_out: Reading<Option<RuleAction>>,
    /// How many rules there are (the cap does not limit this count).
    pub rule_count: u32,
    /// The rules, at most [`MAX_FIREWALL_RULES`]; empty when `rules_hidden`.
    pub rules: Vec<FirewallRule>,
    /// Rules left out because of the cap.
    pub truncated: u32,
    /// The rules were withheld because the asking account may see only states and counts.
    pub rules_hidden: bool,
    /// A sentence about this source for the page (for example "Another firewall may be in charge"), or none.
    pub note: Option<String>,
    /// Who read it (the agent sets it; the helper's own reply says `Local`).
    #[serde(default)]
    pub via: crate::read_via::ReadVia,
}

impl FirewallSource {
    /// A view of `source` with no rules yet.
    pub fn new(source: RuleSource) -> FirewallSource {
        FirewallSource {
            source,
            states: Vec::new(),
            switches: Vec::new(),
            default_in: Reading::Available(None),
            default_out: Reading::Available(None),
            rule_count: 0,
            rules: Vec::new(),
            truncated: 0,
            rules_hidden: false,
            note: None,
            via: crate::read_via::ReadVia::Local,
        }
    }

    /// The same view, read by `via`.
    pub fn with_via(mut self, via: crate::read_via::ReadVia) -> FirewallSource {
        self.via = via;
        self
    }

    /// Takes `rules`, keeping the count and capping the list.
    pub fn with_rules(mut self, mut rules: Vec<FirewallRule>) -> FirewallSource {
        self.rule_count = u32::try_from(rules.len()).unwrap_or(u32::MAX);
        self.truncated = u32::try_from(rules.len().saturating_sub(MAX_FIREWALL_RULES)).unwrap_or(u32::MAX);
        rules.truncate(MAX_FIREWALL_RULES);
        self.rules = rules;
        self
    }

    /// States and counts only.
    pub fn counts_only(mut self) -> FirewallSource {
        self.rules = Vec::new();
        self.truncated = 0;
        self.rules_hidden = true;
        self
    }

    /// What `access` (the restriction table) lets a caller have of this view; `None` when denied.
    pub fn for_access(self, access: Access) -> Option<FirewallSource> {
        match access {
            Access::Full => Some(self),
            Access::CountsOnly => Some(self.counts_only()),
            Access::Denied => None,
        }
    }
}

/// What the Firewall page shows: every source the machine has (ADR 0031 section 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallView {
    /// The system.
    pub os: crate::helper::HelperHost,
    /// One entry per reader that answered (or said why not, in its `note`).
    pub sources: Vec<FirewallSource>,
}

/// Reads a firewall. Implemented per OS: the agent's readers need no rights, the helper's need root.
pub trait FirewallReader: Send + Sync {
    /// The firewall as the OS reports it.
    fn read(&self) -> Result<FirewallSource, PlatformError>;
}

/// Cuts a text field to [`MAX_RULE_TEXT`] characters.
pub fn clip(s: &str) -> String {
    s.trim().chars().take(MAX_RULE_TEXT).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(i: usize) -> FirewallRule {
        FirewallRule {
            ports: Reading::Available(Some("22".into())),
            ..FirewallRule::new(RuleSource::Nftables, format!("rule {i}"), RuleDirection::In, RuleAction::Allow)
        }
    }

    #[test]
    fn rules_are_capped_but_counted() {
        let v = FirewallSource::new(RuleSource::Nftables).with_rules((0..MAX_FIREWALL_RULES + 5).map(rule).collect());
        assert_eq!(
            (v.rules.len(), v.rule_count, v.truncated),
            (MAX_FIREWALL_RULES, MAX_FIREWALL_RULES as u32 + 5, 5)
        );
    }

    #[test]
    fn the_restriction_table_decides_what_a_caller_gets() {
        let v = FirewallSource::new(RuleSource::Pf).with_rules(vec![rule(1), rule(2)]);
        let full = v.clone().for_access(Access::Full).unwrap();
        assert_eq!((full.rules.len(), full.rules_hidden), (2, false));
        let counts = v.clone().for_access(Access::CountsOnly).unwrap();
        assert_eq!((counts.rules.len(), counts.rule_count, counts.rules_hidden), (0, 2, true));
        assert!(v.for_access(Access::Denied).is_none());
    }

    #[test]
    fn text_is_clipped() {
        assert_eq!(clip(&"x".repeat(1000)).len(), MAX_RULE_TEXT);
        assert_eq!(clip("  a "), "a");
    }
}
