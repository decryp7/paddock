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

/// The kinds of network a rule holds in. Firewalls that know no kinds have all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Networks {
    /// Domain networks.
    pub domain: bool,
    /// Private networks.
    pub private: bool,
    /// Public networks.
    pub public: bool,
}

impl Networks {
    /// Every kind.
    pub const ALL: Networks = Networks {
        domain: true,
        private: true,
        public: true,
    };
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

/// What else a rule asks for, beside its program, ports, addresses and networks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RuleLimit {
    /// Programs of one account, by its security identifier.
    Account(String),
    /// Addresses of this computer, as the firewall prints them.
    LocalAddresses(String),
    /// Kinds of connection, as the firewall prints them ("Wireless").
    InterfaceTypes(String),
    /// Some network connections of this computer, which the rule names.
    Interfaces,
    /// Types of ICMP message, as the firewall prints them.
    IcmpTypes(String),
    /// The other side has to say who it is, or has to be one of a list.
    Identity,
    /// Some users of this computer, whom the rule names.
    LocalAccounts,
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
    /// The kinds of network it holds in.
    pub networks: Reading<Networks>,
    /// Where it came from.
    pub source: RuleSource,
    /// The rule group (Windows `Grouping`, for example "Core Networking"); `None`: it is in none.
    pub group: Reading<Option<String>>,
    /// The Windows service the rule applies to; `None`: it names none.
    pub service: Reading<Option<String>>,
    /// The protocol as the firewall prints it (`tcp`, `udp`, `icmp`, a number); `None`: every protocol.
    pub protocol: Reading<Option<String>>,
    /// The app package it holds for, by its security identifier (Windows' Store apps); `None`: it names none.
    pub package: Reading<Option<String>>,
    /// What else has to be so. Empty: nothing.
    pub limits: Reading<Vec<RuleLimit>>,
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
            networks: Reading::Available(Networks::ALL),
            source,
            group: none(),
            service: none(),
            protocol: none(),
            package: none(),
            limits: Reading::Available(Vec::new()),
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

/// Rules that the reader found and could not show as what they are. Such a rule is never shown as wider or narrower than it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    /// How many; `None`: nobody knows how many, or whether there are any.
    pub count: Option<u32>,
    /// Why, as a sentence.
    pub why: String,
}

/// Why the rules are missing for an account that may see only states and counts.
pub const RULES_HIDDEN: &str = "Only the owner of this computer or an administrator sees them.";
/// What stands for the rules until a reader has put them in.
const RULES_NOT_READ: &str = "Nobody has read them.";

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
    /// How many rules there are. The cap does not limit this count, and it does not hold those of `left_out`.
    pub rule_count: Reading<u32>,
    /// The rules, at most [`MAX_FIREWALL_RULES`], or why they are not there. An empty list means that there are none that a reader can show.
    pub rules: Reading<Vec<FirewallRule>>,
    /// Rules that are not in the list, beside those over the cap.
    pub left_out: Vec<LeftOut>,
    /// A sentence about this source for the page (for example "Another firewall may be in charge"), or none.
    pub note: Option<String>,
    /// Who read it (the agent sets it; the helper's own reply says `Local`).
    #[serde(default)]
    pub via: crate::read_via::ReadVia,
}

impl FirewallSource {
    /// A view of `source` whose rules nobody has read yet.
    pub fn new(source: RuleSource) -> FirewallSource {
        FirewallSource {
            source,
            states: Vec::new(),
            switches: Vec::new(),
            default_in: Reading::Available(None),
            default_out: Reading::Available(None),
            rule_count: Reading::unavailable(RULES_NOT_READ),
            rules: Reading::unavailable(RULES_NOT_READ),
            left_out: Vec::new(),
            note: None,
            via: crate::read_via::ReadVia::Local,
        }
    }

    /// The same view, read by `via`.
    pub fn with_via(mut self, via: crate::read_via::ReadVia) -> FirewallSource {
        self.via = via;
        self
    }

    /// A view of `source` that could not be read.
    pub fn not_read(source: RuleSource, why: &str) -> FirewallSource {
        FirewallSource {
            rule_count: Reading::unavailable(why),
            rules: Reading::unavailable(why),
            ..FirewallSource::new(source)
        }
    }

    /// Takes `rules`, keeping the count and capping the list.
    pub fn with_rules(mut self, mut rules: Vec<FirewallRule>) -> FirewallSource {
        self.rule_count = Reading::Available(u32::try_from(rules.len()).unwrap_or(u32::MAX));
        rules.truncate(MAX_FIREWALL_RULES);
        self.rules = Reading::Available(rules);
        self
    }

    /// Says that `count` rules are not in the list. None left out needs no line.
    pub fn leaving_out(mut self, count: Option<u32>, why: &str) -> FirewallSource {
        if count != Some(0) {
            self.left_out.push(LeftOut { count, why: why.into() });
        }
        self
    }

    /// States and counts only.
    pub fn counts_only(mut self) -> FirewallSource {
        if self.rules.value().is_some() {
            self.rules = Reading::unavailable(RULES_HIDDEN);
        }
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

/// Cuts a text field to [`MAX_RULE_TEXT`] characters. "…" at its end says that there was more.
pub fn clip(s: &str) -> String {
    let s = s.trim();
    if s.chars().nth(MAX_RULE_TEXT).is_none() {
        return s.into();
    }
    s.chars().take(MAX_RULE_TEXT - 1).chain(['…']).collect()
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
            (v.rules.value().unwrap().len(), v.rule_count),
            (MAX_FIREWALL_RULES, Reading::Available(MAX_FIREWALL_RULES as u32 + 5))
        );
    }

    #[test]
    fn the_restriction_table_decides_what_a_caller_gets() {
        let v = FirewallSource::new(RuleSource::Pf).with_rules(vec![rule(1), rule(2)]);
        let full = v.clone().for_access(Access::Full).unwrap();
        assert_eq!(full.rules.value().map(Vec::len), Some(2));
        let counts = v.clone().for_access(Access::CountsOnly).unwrap();
        assert_eq!(
            (counts.rules, counts.rule_count),
            (Reading::unavailable(RULES_HIDDEN), Reading::Available(2))
        );
        // Whoever may not see them is not told that this is the reason when there is another one.
        let broken = FirewallSource::not_read(RuleSource::Pf, "no answer").counts_only();
        assert_eq!(
            (broken.rules, broken.rule_count),
            (Reading::unavailable("no answer"), Reading::unavailable("no answer"))
        );
        assert!(v.for_access(Access::Denied).is_none());
    }

    /// A reader that forgets its rules has none that look like "there are none".
    #[test]
    fn rules_that_nobody_read_are_not_known() {
        let v = FirewallSource::new(RuleSource::Pf);
        assert!(v.rules.value().is_none() && v.rule_count.value().is_none());
        let v = v
            .with_rules(Vec::new())
            .leaving_out(Some(0), "a")
            .leaving_out(Some(2), "b")
            .leaving_out(None, "c");
        assert_eq!(
            v.left_out.iter().map(|l| (l.count, l.why.as_str())).collect::<Vec<_>>(),
            [(Some(2), "b"), (None, "c")]
        );
    }

    #[test]
    fn text_is_clipped() {
        let (whole, cut) = (clip(&"x".repeat(MAX_RULE_TEXT)), clip(&"x".repeat(1000)));
        assert_eq!((whole.chars().count(), cut.chars().count()), (MAX_RULE_TEXT, MAX_RULE_TEXT));
        assert_eq!(
            (whole.contains('…'), cut.ends_with('…')),
            (false, true),
            "a list that was cut says so"
        );
        assert_eq!(clip("  a "), "a");
    }
}
