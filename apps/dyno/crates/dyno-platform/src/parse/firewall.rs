//! Bounded parsers for what firewalls print (ADR 0027 WP-9): `socketfilterfw` (macOS Application Firewall), `pfctl` (macOS `pf`),
//! `nft -j list ruleset` (Linux), and the mapping of Windows' `INetFwRule` properties. None panics on any input; every one caps its
//! output. Rule addresses are data for the answer only: nothing here logs them.

use dyno_core::firewall::{
    clip, FirewallProfile, FirewallRule, FirewallSource, FirewallSwitch, ProfileState, RuleAction, RuleDirection, RuleSource,
    MAX_FIREWALL_RULES,
};
use dyno_core::metrics::Reading;
use serde_json::Value;

/// The most lines or JSON items read from one output.
const MAX_ITEMS: usize = 100_000;
/// The most bytes of `nft -j` output read (the helper's reply frame is 4 MB).
pub const MAX_NFT_BYTES: usize = 4 * 1024 * 1024;
/// The most bytes of `pfctl` rule output read.
pub const MAX_PF_BYTES: usize = 4 * 1024 * 1024;

/// Why an output could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirewallParseError {
    /// The output is larger than the limit.
    TooLarge,
    /// The output is not what the tool prints.
    Unrecognised(String),
}

impl std::fmt::Display for FirewallParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FirewallParseError::TooLarge => f.write_str("The firewall's rule list is larger than Dyno reads."),
            FirewallParseError::Unrecognised(w) => write!(f, "The firewall tool printed something Dyno does not recognise ({w})."),
        }
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(80)
        .collect()
}

// ---------------------------------------------------------------- macOS Application Firewall

/// `socketfilterfw --getglobalstate`: "Firewall is enabled. (State = 1)". `None` when the line is not recognised.
pub fn parse_alf_global_state(text: &str) -> Option<bool> {
    let t = text.to_ascii_lowercase();
    let state = t
        .split("state =")
        .nth(1)
        .map(|s| s.trim_start().chars().take_while(char::is_ascii_digit).collect::<String>());
    match state.as_deref() {
        Some("0") => Some(false),
        Some(n) if !n.is_empty() => Some(true),
        _ if t.contains("disabled") => Some(false),
        _ if t.contains("enabled") => Some(true),
        _ => None,
    }
}

/// `--getblockall` ("Block all DISABLED!") and `--getstealthmode` ("Stealth mode enabled"): on or off, `None` if unclear.
pub fn parse_alf_switch(text: &str) -> Option<bool> {
    let t = text.to_ascii_lowercase();
    if t.contains("disabled") {
        Some(false)
    } else if t.contains("enabled") {
        Some(true)
    } else {
        None
    }
}

/// `socketfilterfw --listapps`: "N :  /path/App.app" followed by "( Allow incoming connections )" or "( Block ... )".
pub fn parse_alf_apps(text: &str) -> Vec<FirewallRule> {
    let mut out: Vec<FirewallRule> = Vec::new();
    let mut path: Option<String> = None;
    for line in text.lines().take(MAX_ITEMS) {
        let t = line.trim();
        if let Some((num, rest)) = t.split_once(" :") {
            if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                path = Some(clip(rest));
                continue;
            }
        }
        if t.starts_with('(') {
            let lower = t.to_ascii_lowercase();
            let action = if lower.contains("block") {
                Some(RuleAction::Block)
            } else if lower.contains("allow") {
                Some(RuleAction::Allow)
            } else {
                None
            };
            if let (Some(p), Some(action)) = (path.take(), action) {
                let name = clip(p.rsplit('/').next().unwrap_or(&p).trim_end_matches(".app"));
                out.push(FirewallRule {
                    program: Reading::Available(Some(p)),
                    ..FirewallRule::new(RuleSource::ApplicationFirewall, name, RuleDirection::In, action)
                });
            }
        }
    }
    out
}

/// The Application Firewall as a view from the four outputs. Only the first has to be there: what one of the others could not say
/// stands in the view with its reason.
pub fn alf_view(
    global: &str,
    block_all: Reading<String>,
    stealth: Reading<String>,
    apps: Reading<String>,
) -> Result<FirewallSource, FirewallParseError> {
    let enabled = parse_alf_global_state(global).ok_or_else(|| FirewallParseError::Unrecognised(first_line(global)))?;
    let mut v = FirewallSource::new(RuleSource::ApplicationFirewall);
    match apps {
        Reading::Available(text) => v = v.with_rules(parse_alf_apps(&text)),
        Reading::Unavailable(why) => v.note = Some(format!("The list of apps could not be read. {why}")),
    }
    v.states.push(ProfileState {
        profile: FirewallProfile::All,
        enabled: Reading::Available(enabled),
    });
    for (switch, said) in [(FirewallSwitch::BlockAll, block_all), (FirewallSwitch::Stealth, stealth)] {
        let state = match said {
            Reading::Available(text) => match parse_alf_switch(&text) {
                Some(on) => Reading::Available(on),
                None => Reading::unavailable(FirewallParseError::Unrecognised(first_line(&text)).to_string()),
            },
            Reading::Unavailable(why) => Reading::Unavailable(why),
        };
        v.switches.push((switch, state));
    }
    Ok(v)
}

// ---------------------------------------------------------------- pf

/// `pfctl -s info`: "Status: Enabled for 0 days ..." or "Status: Disabled".
pub fn parse_pf_status(text: &str) -> Option<bool> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("Status:"))?;
    let rest = line.trim_start_matches("Status:").trim().to_ascii_lowercase();
    if rest.starts_with("enabled") {
        Some(true)
    } else if rest.starts_with("disabled") {
        Some(false)
    } else {
        None
    }
}

const PF_STOP: [&str; 14] = [
    "port", "flags", "keep", "modulate", "synproxy", "queue", "label", "user", "group", "tagged", "tag", "os", "to", "from",
];

/// The words after `key` up to the next keyword: one word, `= word`, or a `{ a b }` list kept whole.
fn pf_value(tokens: &[&str], key: &str) -> Option<String> {
    let at = tokens.iter().position(|t| *t == key)?;
    let (mut words, mut depth): (Vec<&str>, i32) = (Vec::new(), 0);
    for t in &tokens[at + 1..] {
        match *t {
            "{" => {
                depth += 1;
                words.push(t);
            }
            "}" => {
                depth -= 1;
                words.push(t);
                if depth <= 0 {
                    break;
                }
            }
            _ if depth > 0 => words.push(t),
            "=" => words.push(t),
            s if PF_STOP.contains(&s) => break,
            _ => {
                words.push(t);
                break;
            }
        }
    }
    let joined = words.join(" ");
    (!joined.is_empty()).then(|| clip(&joined))
}

/// `pfctl -s rules`: one rule per line. Lines that are not filter rules (anchors, `scrub`, `set`, ALTQ notices) are skipped.
pub fn parse_pf_rules(text: &str) -> Vec<FirewallRule> {
    let mut out = Vec::new();
    for line in text.lines().take(MAX_ITEMS) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let action = match tokens.first().copied() {
            Some("pass") => RuleAction::Allow,
            Some("block") => RuleAction::Block,
            _ => continue,
        };
        let direction = if tokens.contains(&"in") {
            RuleDirection::In
        } else if tokens.contains(&"out") {
            RuleDirection::Out
        } else {
            RuleDirection::Any
        };
        let from = pf_value(&tokens, "from");
        let to = pf_value(&tokens, "to");
        let addresses = match (from, to) {
            (Some(f), Some(t)) => Some(clip(&format!("from {f} to {t}"))),
            (Some(f), None) => Some(clip(&format!("from {f}"))),
            (None, Some(t)) => Some(clip(&format!("to {t}"))),
            (None, None) => None,
        }
        .filter(|a| a != "from any to any");
        out.push(FirewallRule {
            ports: Reading::Available(pf_value(&tokens, "port")),
            addresses: Reading::Available(addresses),
            protocol: Reading::Available(pf_value(&tokens, "proto")),
            ..FirewallRule::new(RuleSource::Pf, format!("pf rule {}", out.len() + 1), direction, action)
        });
        if out.len() > MAX_FIREWALL_RULES + 1024 {
            break;
        }
    }
    out
}

/// `pfctl -s info` plus `pfctl -s rules` (and the anchors' rules, appended) as a view.
pub fn pf_view(info: &str, rules: &str) -> Result<FirewallSource, FirewallParseError> {
    if rules.len() > MAX_PF_BYTES {
        return Err(FirewallParseError::TooLarge);
    }
    let enabled = parse_pf_status(info).ok_or_else(|| FirewallParseError::Unrecognised(first_line(info)))?;
    let mut v = FirewallSource::new(RuleSource::Pf).with_rules(parse_pf_rules(rules));
    v.states.push(ProfileState {
        profile: FirewallProfile::All,
        enabled: Reading::Available(enabled),
    });
    Ok(v)
}

// ---------------------------------------------------------------- nftables

fn nft_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(clip(s)),
        Value::Number(n) => Some(n.to_string()),
        Value::Object(o) => {
            if let Some(p) = o.get("prefix") {
                return Some(clip(&format!("{}/{}", p["addr"].as_str()?, p["len"].as_u64()?)));
            }
            if let Some(r) = o.get("range").and_then(Value::as_array) {
                return Some(clip(&format!("{}-{}", nft_text(r.first()?)?, nft_text(r.get(1)?)?)));
            }
            if let Some(s) = o.get("set").and_then(Value::as_array) {
                return nft_list(s);
            }
            None
        }
        Value::Array(a) => nft_list(a),
        _ => None,
    }
}

/// A list of values; `None` when Dyno does not know the form of one of them, because a list without it would name less than the rule.
fn nft_list(items: &[Value]) -> Option<String> {
    let known: Option<Vec<String>> = items.iter().take(32).map(nft_text).collect();
    Some(clip(&known?.join(",")))
}

/// What the matches of an nft rule on ports or addresses name: `None` for no such match, not known when one has a form Dyno does not know.
fn nft_named(matches: &[Option<String>], what: &str) -> Reading<Option<String>> {
    match matches.iter().cloned().collect::<Option<Vec<String>>>() {
        Some(all) => Reading::Available((!all.is_empty()).then(|| clip(&all.join("; ")))),
        None => Reading::unavailable(format!("The rule names {what} in a form that Dyno does not know.")),
    }
}

/// The policy of a base chain; `None` when it states none.
fn nft_policy(p: &Value) -> Reading<Option<RuleAction>> {
    match (p, p.as_str()) {
        (Value::Null, _) => Reading::Available(None),
        (_, Some("accept")) => Reading::Available(Some(RuleAction::Allow)),
        (_, Some("drop" | "reject")) => Reading::Available(Some(RuleAction::Block)),
        _ => Reading::unavailable(format!("nftables gave a policy that Dyno does not know: {}", clip(&p.to_string()))),
    }
}

/// Whether nftables filters. It has no off switch: it counts as on when a base chain blocks or a rule decides something. A policy that
/// is not known decides it only when nothing else does.
fn nft_filters(policies: [&Reading<Option<RuleAction>>; 2], any_rule: bool) -> Reading<bool> {
    if any_rule || policies.iter().any(|p| p.value() == Some(&Some(RuleAction::Block))) {
        return Reading::Available(true);
    }
    match policies.iter().find_map(|p| p.unavailable_reason()) {
        Some(why) => Reading::unavailable(why),
        None => Reading::Available(false),
    }
}

/// `nft -j list ruleset` as a view: rules of base chains with a hook (`input`, `output`, `forward`) and their policies.
pub fn parse_nft(json: &str) -> Result<FirewallSource, FirewallParseError> {
    if json.len() > MAX_NFT_BYTES {
        return Err(FirewallParseError::TooLarge);
    }
    let v: Value = serde_json::from_str(json).map_err(|_| FirewallParseError::Unrecognised(first_line(json)))?;
    let items = v["nftables"]
        .as_array()
        .ok_or_else(|| FirewallParseError::Unrecognised(first_line(json)))?;
    // First pass: which chains are hooked, and with which policy.
    let mut hooks: Vec<(String, String, String, String)> = Vec::new();
    let mut view = FirewallSource::new(RuleSource::Nftables);
    for item in items.iter().take(MAX_ITEMS) {
        let Some(c) = item.get("chain") else { continue };
        let Some(hook) = c["hook"].as_str() else { continue };
        let (fam, table, name) = (c["family"].as_str(), c["table"].as_str(), c["name"].as_str());
        let default = match hook {
            "input" => Some(&mut view.default_in),
            "output" => Some(&mut view.default_out),
            _ => None,
        };
        // The first chain that states a policy counts.
        if let Some(d) = default.filter(|d| **d == Reading::Available(None)) {
            *d = nft_policy(&c["policy"]);
        }
        if let (Some(f), Some(t), Some(n)) = (fam, table, name) {
            hooks.push((f.into(), t.into(), n.into(), hook.into()));
        }
    }
    let mut rules = Vec::new();
    for item in items.iter().take(MAX_ITEMS) {
        let Some(r) = item.get("rule") else { continue };
        let key = (
            r["family"].as_str().unwrap_or(""),
            r["table"].as_str().unwrap_or(""),
            r["chain"].as_str().unwrap_or(""),
        );
        let Some(hook) = hooks
            .iter()
            .find(|h| (h.0.as_str(), h.1.as_str(), h.2.as_str()) == key)
            .map(|h| h.3.as_str())
        else {
            continue;
        };
        let exprs = r["expr"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let action = exprs.iter().rev().find_map(|e| {
            let o = e.as_object()?;
            if o.contains_key("accept") {
                Some(RuleAction::Allow)
            } else if o.contains_key("drop") || o.contains_key("reject") {
                Some(RuleAction::Block)
            } else {
                None
            }
        });
        let Some(action) = action else { continue };
        let (mut ports, mut addrs, mut protocols) = (Vec::new(), Vec::new(), Vec::<String>::new());
        // A match that is there and cannot be written down is kept as such: without it the rule would look wider than it is.
        for e in exprs {
            let m = &e["match"];
            let (left, right) = (&m["left"]["payload"], &m["right"]);
            if let Some(field) = left["field"].as_str() {
                let val = nft_text(right);
                let proto = left["protocol"].as_str().unwrap_or("");
                match field {
                    "dport" | "sport" => {
                        ports.push(val.map(|v| format!("{proto} {field} {v}")));
                        if !proto.is_empty() && !protocols.iter().any(|p| p == proto) {
                            protocols.push(proto.to_string());
                        }
                    }
                    "saddr" | "daddr" => addrs.push(val.map(|v| format!("{field} {v}"))),
                    _ => {}
                }
            }
        }
        let name = clip(&format!(
            "{} {} #{}",
            r["table"].as_str().unwrap_or("?"),
            r["chain"].as_str().unwrap_or("?"),
            r["handle"]
        ));
        let direction = match hook {
            "input" => RuleDirection::In,
            "output" => RuleDirection::Out,
            _ => RuleDirection::Any,
        };
        rules.push(FirewallRule {
            ports: nft_named(&ports, "ports"),
            addresses: nft_named(&addrs, "addresses"),
            protocol: Reading::Available(protocols.into_iter().next()),
            ..FirewallRule::new(RuleSource::Nftables, name, direction, action)
        });
        if rules.len() > MAX_FIREWALL_RULES + 1024 {
            break;
        }
    }
    let enabled = nft_filters([&view.default_in, &view.default_out], !rules.is_empty());
    view.states.push(ProfileState {
        profile: FirewallProfile::All,
        enabled,
    });
    Ok(view.with_rules(rules))
}

// ---------------------------------------------------------------- Windows

/// The properties of an `INetFwRule` as COM gives them, for the pure mapping below. A property that Windows would not give is
/// `Unavailable`; an empty text is one that the rule leaves open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawWinRule {
    /// `Name`.
    pub name: Reading<String>,
    /// `Direction`: 1 in, 2 out.
    pub direction: Reading<i32>,
    /// `Action`: 0 block, 1 allow.
    pub action: Reading<i32>,
    /// `Enabled`.
    pub enabled: Reading<bool>,
    /// `Profiles`: a bit mask (1 domain, 2 private, 4 public, 0x7fffffff all).
    pub profiles: Reading<i32>,
    /// `ApplicationName`.
    pub application: Reading<String>,
    /// `LocalPorts`; `*` means any.
    pub local_ports: Reading<String>,
    /// `RemotePorts`; `*` means any.
    pub remote_ports: Reading<String>,
    /// `RemoteAddresses`; `*` means any.
    pub addresses: Reading<String>,
    /// `Grouping`.
    pub group: Reading<String>,
    /// `ServiceName`.
    pub service: Reading<String>,
    /// `Protocol`: an IANA number, 256 for any.
    pub protocol: Reading<i32>,
}

fn win_profile(mask: i32) -> FirewallProfile {
    match mask {
        1 => FirewallProfile::Domain,
        2 => FirewallProfile::Private,
        4 => FirewallProfile::Public,
        _ => FirewallProfile::All,
    }
}

/// The protocol name for an IANA number as `INetFwRule.Protocol` gives it; 256 (any) is none.
fn win_protocol(n: i32) -> Reading<Option<String>> {
    Reading::Available(Some(match n {
        256 => return Reading::Available(None),
        6 => "tcp".into(),
        17 => "udp".into(),
        1 => "icmpv4".into(),
        58 => "icmpv6".into(),
        n if (0..256).contains(&n) => n.to_string(),
        _ => return Reading::unavailable(format!("Windows gave a protocol number that Dyno does not know: {n}")),
    }))
}

/// What a rule names: `None` for an empty text or `*` (any).
fn win_named(text: &Reading<String>) -> Reading<Option<String>> {
    text.clone()
        .map(|s| Some(s.trim()).filter(|s| !s.is_empty() && *s != "*").map(clip))
}

/// The ports of both sides in one text ("local 80; remote 443"); when one side could not be read, the whole is not known.
fn win_ports(local: &Reading<String>, remote: &Reading<String>) -> Reading<Option<String>> {
    let mut named = Vec::new();
    for (side, ports) in [("local", local), ("remote", remote)] {
        match win_named(ports) {
            Reading::Available(Some(p)) => named.push(format!("{side} {p}")),
            Reading::Available(None) => {}
            Reading::Unavailable(why) => return Reading::Unavailable(why),
        }
    }
    Reading::Available((!named.is_empty()).then(|| clip(&named.join("; "))))
}

/// Maps one Windows rule. Rules of several profiles (not all) are reported for the first profile in the mask.
pub fn map_windows_rule(r: &RawWinRule) -> FirewallRule {
    let first = |mask: i32| {
        [1, 2, 4]
            .into_iter()
            .find(|b| mask != 0x7fff_ffff && mask & b != 0)
            .unwrap_or(0x7fff_ffff)
    };
    FirewallRule {
        name: match &r.name {
            Reading::Available(n) => clip(n),
            Reading::Unavailable(_) => "(name not known)".into(),
        },
        direction: r.direction.clone().map(|d| match d {
            1 => RuleDirection::In,
            2 => RuleDirection::Out,
            _ => RuleDirection::Any,
        }),
        action: r.action.clone().map(|a| if a == 0 { RuleAction::Block } else { RuleAction::Allow }),
        enabled: r.enabled.clone(),
        program: win_named(&r.application),
        ports: win_ports(&r.local_ports, &r.remote_ports),
        addresses: win_named(&r.addresses),
        profile: r.profiles.clone().map(|m| win_profile(first(m))),
        source: RuleSource::WindowsFirewall,
        group: win_named(&r.group),
        service: win_named(&r.service),
        protocol: match &r.protocol {
            Reading::Available(n) => win_protocol(*n),
            Reading::Unavailable(why) => Reading::Unavailable(why.clone()),
        },
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    /// A rule that is on, allows incoming traffic and leaves everything else open.
    pub(crate) fn win_rule(name: &str) -> RawWinRule {
        let open = || Reading::Available(String::new());
        RawWinRule {
            name: Reading::Available(name.into()),
            direction: Reading::Available(1),
            action: Reading::Available(1),
            enabled: Reading::Available(true),
            profiles: Reading::Available(0x7fff_ffff),
            application: open(),
            local_ports: open(),
            remote_ports: open(),
            addresses: open(),
            group: open(),
            service: open(),
            protocol: Reading::Available(256),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fixtures::win_rule;

    fn said<T>(v: T) -> Reading<T> {
        Reading::Available(v)
    }
    fn text(s: &str) -> Reading<String> {
        said(s.into())
    }
    fn names(s: &str) -> Reading<Option<String>> {
        said(Some(s.into()))
    }
    fn unread<T>() -> Reading<T> {
        Reading::unavailable("no answer")
    }

    const APPS: &str = "Total number of apps = 3 \n\n1 :  /Applications/Example Sync.app\n\t ( Allow incoming connections ) \n\n\
2 :  /usr/libexec/exampled\n\t ( Block incoming connections ) \n\n3 :  /Applications/NoVerdict.app\n";

    #[test]
    fn application_firewall_outputs_become_a_view() {
        let v = alf_view(
            "Firewall is enabled. (State = 1)",
            text("Block all DISABLED! "),
            text("Stealth mode enabled"),
            text(APPS),
        )
        .unwrap();
        assert_eq!(
            v.states,
            [ProfileState {
                profile: FirewallProfile::All,
                enabled: said(true)
            }]
        );
        assert_eq!(
            v.switches,
            [(FirewallSwitch::BlockAll, said(false)), (FirewallSwitch::Stealth, said(true))]
        );
        assert_eq!(v.rule_count, 2, "an app with no verdict line is not a rule");
        assert_eq!(
            (v.rules[0].name.as_str(), &v.rules[0].action),
            ("Example Sync", &said(RuleAction::Allow))
        );
        assert_eq!(
            (&v.rules[1].program, &v.rules[1].action),
            (&names("/usr/libexec/exampled"), &said(RuleAction::Block))
        );
        assert_eq!(parse_alf_global_state("Firewall is disabled. (State = 0)"), Some(false));
        assert_eq!(
            parse_alf_global_state("Firewall is on for specific services (State = 2)"),
            Some(true)
        );
        assert!(alf_view("sfltool: nope", text(""), text(""), text("")).is_err());
    }

    /// Reading failed: which answer. The other parts of the view stay as they were read.
    #[test]
    fn a_part_of_the_application_firewall_that_could_not_be_read_is_not_known() {
        let on = "Firewall is enabled. (State = 1)";
        let v = alf_view(on, unread(), text("nonsense"), unread()).unwrap();
        assert_eq!(v.states[0].enabled, said(true));
        assert_eq!(v.switches[0], (FirewallSwitch::BlockAll, unread()));
        assert!(
            v.switches[1].1.unavailable_reason().is_some_and(|why| why.contains("nonsense")),
            "{:?}",
            v.switches
        );
        assert_eq!(v.note.as_deref(), Some("The list of apps could not be read. no answer"));
        let read = alf_view(on, text("Block all DISABLED!"), text("Stealth mode disabled"), text("")).unwrap();
        assert_eq!((read.note, read.rule_count), (None, 0), "read, and there are none");
    }

    const PF: &str = "No ALTQ support in kernel\nscrub-anchor \"com.apple/*\" all fragment reassemble\nblock drop in all\n\
pass out all flags S/SA keep state\npass in quick on en0 inet proto tcp from 192.0.2.0/24 to any port = ssh flags S/SA keep state\n\
block drop in quick inet6 proto udp from any to { 2001:db8::1 2001:db8::2 } port = 5353\nanchor \"com.apple/*\" all\n";

    #[test]
    fn pf_rules_keep_direction_action_ports_and_addresses() {
        let rules = parse_pf_rules(PF);
        assert_eq!(rules.len(), 4);
        assert_eq!(
            (&rules[0].direction, &rules[0].action, &rules[0].addresses),
            (&said(RuleDirection::In), &said(RuleAction::Block), &said(None))
        );
        assert_eq!(rules[1].direction, said(RuleDirection::Out));
        assert_eq!(rules[2].addresses, names("from 192.0.2.0/24 to any"));
        assert_eq!(rules[2].ports, names("= ssh"));
        assert_eq!(rules[2].protocol, names("tcp"));
        assert_eq!(rules[3].addresses, names("from any to { 2001:db8::1 2001:db8::2 }"));
        assert!(rules.iter().all(|r| r.source == RuleSource::Pf && r.name.starts_with("pf rule ")));
        let v = pf_view("Status: Enabled for 1 days 02:03:04   Debug: Urgent\n", PF).unwrap();
        assert_eq!(v.states[0].enabled, said(true));
        assert_eq!(pf_view("Status: Disabled\n", "").unwrap().states[0].enabled, said(false));
        assert!(pf_view("pfctl: /dev/pf: Permission denied", "").is_err());
    }

    const NFT: &str = r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},
{"table":{"family":"inet","name":"filter","handle":1}},
{"chain":{"family":"inet","table":"filter","name":"input","handle":1,"type":"filter","hook":"input","prio":0,"policy":"drop"}},
{"chain":{"family":"inet","table":"filter","name":"output","handle":2,"type":"filter","hook":"output","prio":0,"policy":"accept"}},
{"chain":{"family":"inet","table":"filter","name":"helper","handle":3}},
{"rule":{"family":"inet","table":"filter","chain":"input","handle":4,"expr":[{"match":{"op":"==","left":{"payload":{"protocol":"tcp","field":"dport"}},"right":22}},{"accept":null}]}},
{"rule":{"family":"inet","table":"filter","chain":"input","handle":5,"expr":[{"match":{"op":"==","left":{"payload":{"protocol":"ip","field":"saddr"}},"right":{"prefix":{"addr":"198.51.100.0","len":24}}}},{"drop":null}]}},
{"rule":{"family":"inet","table":"filter","chain":"helper","handle":6,"expr":[{"accept":null}]}},
{"rule":{"family":"inet","table":"filter","chain":"input","handle":7,"expr":[{"counter":{"packets":0,"bytes":0}}]}}]}"#;

    #[test]
    fn nft_hooked_chains_give_policies_and_rules() {
        let v = parse_nft(NFT).unwrap();
        assert_eq!(
            (&v.default_in, &v.default_out),
            (&said(Some(RuleAction::Block)), &said(Some(RuleAction::Allow)))
        );
        assert_eq!(v.states[0].enabled, said(true));
        assert_eq!(v.rule_count, 2, "unhooked chains and rules with no verdict are not listed");
        assert_eq!(
            (&v.rules[0].direction, &v.rules[0].action),
            (&said(RuleDirection::In), &said(RuleAction::Allow))
        );
        assert_eq!(v.rules[0].ports, names("tcp dport 22"));
        assert_eq!(v.rules[0].protocol, names("tcp"));
        assert_eq!(
            (&v.rules[1].action, &v.rules[1].addresses),
            (&said(RuleAction::Block), &names("saddr 198.51.100.0/24"))
        );
    }

    fn nft_chains(input: &str, output: &str) -> FirewallSource {
        let chain = |name: &str, policy: &str| {
            format!(r#"{{"chain":{{"family":"inet","table":"f","name":"{name}","type":"filter","hook":"{name}","prio":0{policy}}}}}"#)
        };
        parse_nft(&format!(
            r#"{{"nftables":[{},{}]}}"#,
            chain("input", input),
            chain("output", output)
        ))
        .unwrap()
    }

    /// Chain policies: what is known, and whether the firewall counts as on.
    #[test]
    fn an_nft_policy_that_dyno_does_not_know_is_not_no_policy_and_not_off() {
        let (allow, block, odd) = (r#","policy":"accept""#, r#","policy":"drop""#, r#","policy":"mystery""#);
        for (input, output, default_in, enabled) in [
            (allow, allow, Some(Some(RuleAction::Allow)), Some(false)),
            (block, allow, Some(Some(RuleAction::Block)), Some(true)),
            ("", allow, Some(None), Some(false)),
            (odd, allow, None, None),
            (odd, block, None, Some(true)),
        ] {
            let v = nft_chains(input, output);
            assert_eq!(v.default_in.value().copied(), default_in, "{input} {output}");
            assert_eq!(v.states[0].enabled.value().copied(), enabled, "{input} {output}");
        }
        assert!(nft_chains(odd, allow).default_in.unavailable_reason().unwrap().contains("mystery"));
    }

    #[test]
    fn an_nft_match_in_an_unknown_form_does_not_make_the_rule_look_wider() {
        let odd = NFT.replace(r#""right":22"#, r#""right":{"set":[22,{"map":7}]}"#);
        let v = parse_nft(&odd).unwrap();
        assert!(
            v.rules[0].ports.unavailable_reason().is_some_and(|why| why.contains("ports")),
            "{:?}",
            v.rules[0]
        );
        assert_eq!(v.rules[0].addresses, said(None), "it names no address, and that is known");
        assert_eq!(v.rules[1].ports, said(None));
    }

    #[test]
    fn nft_refuses_the_oversized_and_the_unrecognised_without_panicking() {
        assert_eq!(parse_nft(&" ".repeat(MAX_NFT_BYTES + 1)), Err(FirewallParseError::TooLarge));
        for junk in [
            "",
            "not json",
            "{}",
            r#"{"nftables":7}"#,
            r#"{"nftables":[{"rule":5},{"chain":[]},null]}"#,
        ] {
            let r = parse_nft(junk);
            if let Ok(v) = r {
                assert_eq!(v.rule_count, 0);
            }
        }
        assert!(parse_pf_rules("block").len() == 1 && parse_pf_rules("pass in port").len() == 1);
    }

    #[test]
    fn pf_output_over_the_limit_is_refused_not_parsed() {
        let big = "pass in all\n".repeat(MAX_PF_BYTES / 12 + 2);
        assert_eq!(pf_view("Status: Enabled", &big), Err(FirewallParseError::TooLarge));
    }

    /// A tiny xorshift so the mutation test needs no dependency and replays the same inputs every run.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn mutated_outputs_never_panic_and_stay_within_the_caps() {
        let seeds: [&str; 3] = [PF, NFT, APPS];
        let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
        for round in 0..3_000 {
            let mut bytes = seeds[round % 3].as_bytes().to_vec();
            for _ in 0..1 + next(&mut rng) % 8 {
                let at = (next(&mut rng) as usize) % bytes.len().max(1);
                match next(&mut rng) % 4 {
                    0 => {
                        let last = bytes.len() - 1;
                        bytes[at.min(last)] = next(&mut rng) as u8;
                    }
                    1 => bytes.truncate(at),
                    2 => {
                        let b = b"{}\\"[next(&mut rng) as usize % 3];
                        bytes.insert(at, b);
                    }
                    _ => {
                        let end = (at + 40).min(bytes.len());
                        let chunk = bytes[at..end].to_vec();
                        bytes.extend(chunk);
                    }
                }
                if bytes.is_empty() {
                    bytes.push(b' ');
                }
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            for v in [
                pf_view("Status: Enabled", &text),
                parse_nft(&text),
                alf_view(
                    "Firewall is enabled. (State = 1)",
                    said("".into()),
                    said("".into()),
                    said(text.clone()),
                ),
            ]
            .into_iter()
            .flatten()
            {
                assert!(v.rules.len() <= MAX_FIREWALL_RULES && v.rules.iter().all(|r| r.name.chars().count() <= 256));
            }
        }
    }

    #[test]
    fn windows_rule_properties_map_to_the_one_model() {
        let raw = RawWinRule {
            direction: said(2),
            profiles: said(2 | 4),
            application: text(r"C:\Program Files\Example\x.exe"),
            local_ports: text("*"),
            addresses: text("203.0.113.0/24"),
            group: text("Example Group"),
            service: text("exampled"),
            protocol: said(6),
            ..win_rule("Example allow")
        };
        let r = map_windows_rule(&raw);
        assert_eq!(
            (r.direction, r.action, r.profile),
            (said(RuleDirection::Out), said(RuleAction::Allow), said(FirewallProfile::Private))
        );
        assert_eq!((r.ports, r.addresses), (said(None), names("203.0.113.0/24")));
        assert_eq!(
            (r.group, r.service, r.protocol),
            (names("Example Group"), names("exampled"), names("tcp"))
        );
        let both = map_windows_rule(&RawWinRule {
            local_ports: text("80"),
            remote_ports: text("443"),
            protocol: said(256),
            group: text("*"),
            ..raw.clone()
        });
        assert_eq!(
            (both.ports, both.protocol, both.group),
            (names("local 80; remote 443"), said(None), said(None))
        );
        let all = map_windows_rule(&RawWinRule {
            profiles: said(0x7fff_ffff),
            action: said(0),
            direction: said(1),
            ..raw
        });
        assert_eq!(
            (all.profile, all.action, all.direction),
            (said(FirewallProfile::All), said(RuleAction::Block), said(RuleDirection::In))
        );
    }

    /// Reading failed: which answer, one row per property of a Windows rule. Never "off", "allow", "any program" or "every port".
    #[test]
    fn a_property_windows_would_not_give_is_not_known_and_only_that_one() {
        type Spoil = fn(&mut RawWinRule);
        let rows: [(&str, Spoil); 11] = [
            ("direction", |r| r.direction = unread()),
            ("action", |r| r.action = unread()),
            ("enabled", |r| r.enabled = unread()),
            ("profile", |r| r.profiles = unread()),
            ("program", |r| r.application = unread()),
            ("ports", |r| r.local_ports = unread()),
            ("ports", |r| r.remote_ports = unread()),
            ("addresses", |r| r.addresses = unread()),
            ("group", |r| r.group = unread()),
            ("service", |r| r.service = unread()),
            ("protocol", |r| r.protocol = unread()),
        ];
        for (field, spoil) in rows {
            let mut raw = win_rule("a");
            spoil(&mut raw);
            let v = serde_json::to_value(map_windows_rule(&raw)).unwrap();
            let unknown: Vec<&String> = v
                .as_object()
                .unwrap()
                .iter()
                .filter(|(_, x)| x.get("unavailable").is_some_and(|why| why == "no answer"))
                .map(|(k, _)| k)
                .collect();
            assert_eq!(unknown, [field]);
        }
        let odd = map_windows_rule(&RawWinRule {
            name: unread(),
            protocol: said(-3),
            ..win_rule("a")
        });
        assert_eq!(odd.name, "(name not known)");
        assert!(odd.protocol.unavailable_reason().unwrap().contains("-3"));
    }
}
