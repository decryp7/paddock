//! Bounded parsers for what firewalls print (ADR 0027 WP-9): `socketfilterfw` (macOS Application Firewall), `pfctl` (macOS `pf`),
//! `nft -j list ruleset` (Linux), and the mapping of Windows' `INetFwRule` properties. None panics on any input; every one caps its
//! output. Rule addresses are data for the answer only: nothing here logs them.

use dyno_core::firewall::{
    clip, FirewallProfile, FirewallRule, FirewallSource, FirewallSwitch, Networks, ProfileState, RuleAction, RuleDirection, RuleLimit,
    RuleSource,
};
use dyno_core::metrics::Reading;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The most lines or JSON items read from one output.
const MAX_ITEMS: usize = 100_000;
/// The most bytes of `nft -j` output read (the helper's reply frame is 4 MB).
pub const MAX_NFT_BYTES: usize = 4 * 1024 * 1024;
/// The most bytes of `pfctl` rule output read.
pub const MAX_PF_BYTES: usize = 4 * 1024 * 1024;

/// Why a rule with a condition outside this file's grammar is left out: shown without the condition it would say something else.
const NOT_UNDERSTOOD: &str = "Dyno does not understand every condition.";
const TOO_LONG: &str = "The list is longer than Dyno reads.";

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

/// Empty is an answer: it is only shown, in the message that a text was not understood.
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

/// The apps of the Application Firewall.
struct AlfApps {
    rules: Vec<FirewallRule>,
    /// Apps without a word on what holds for them.
    silent: u32,
    /// Apps that the head counts and the list doesn't have.
    missing: u32,
}

/// `socketfilterfw --listapps`: "Total number of apps = N", and for each "1 :  /path/App.app" followed by "( Allow incoming connections )"
/// or "( Block ... )". `None` without that head: nobody knows then what the answer says.
fn parse_alf_apps(text: &str) -> Option<AlfApps> {
    let lower = text.to_ascii_lowercase();
    let head = lower.split_once("number of apps =")?.1.split_whitespace().next()?;
    let told: u32 = head.parse().ok()?;
    let mut out: Vec<FirewallRule> = Vec::new();
    let mut apps = 0_u32;
    let mut path: Option<String> = None;
    for line in text.lines().take(MAX_ITEMS) {
        let t = line.trim();
        if let Some((num, rest)) = t.split_once(" :") {
            if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                path = Some(clip(rest));
                apps = apps.saturating_add(1);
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
    Some(AlfApps {
        silent: apps.saturating_sub(u32::try_from(out.len()).unwrap_or(u32::MAX)),
        missing: told.saturating_sub(apps),
        rules: out,
    })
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
        Reading::Available(text) => match parse_alf_apps(&text) {
            Some(apps) => {
                v = v
                    .with_rules(apps.rules)
                    .leaving_out(Some(apps.silent), "macOS does not say what holds for the program.")
                    .leaving_out(Some(apps.missing), "Dyno does not understand what macOS says about it.");
            }
            None => {
                let why = FirewallParseError::Unrecognised(first_line(&text)).to_string();
                (v.rules, v.rule_count) = (Reading::unavailable(why.as_str()), Reading::unavailable(why));
            }
        },
        Reading::Unavailable(why) => (v.rules, v.rule_count) = (Reading::unavailable(why.as_str()), Reading::unavailable(why)),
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
///
/// `None`: it says neither.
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

/// One value: a word, or a list in braces kept whole. `None` when it is turned round ("!") or is none.
fn pf_value<'a>(rest: &mut impl Iterator<Item = &'a str>) -> Option<String> {
    let first = rest.next()?;
    let mut words = vec![first];
    if first == "{" {
        loop {
            let word = rest.next()?;
            words.push(word);
            if word == "}" {
                break;
            }
        }
    }
    (!words.iter().any(|w| w.starts_with('!'))).then(|| clip(&words.join(" ")))
}

/// "= ssh" or "1000:2000". Every other comparison says something that a list of ports can't.
fn pf_port<'a>(rest: &mut impl Iterator<Item = &'a str>) -> Option<String> {
    match rest.next()? {
        "=" => rest.next().map(clip),
        range if range.contains(':') && range.bytes().all(|b| b.is_ascii_digit() || b == b':') => Some(clip(range)),
        _ => None,
    }
}

/// One filter rule, whose every word is known. The words are those of `pf-rule` in the grammar of pf.conf(5). The ones that are not
/// here (an interface, a user, a limit of its states and more) limit the rule, so `None` stands for a rule that has one.
fn pf_rule(line: &str, action: RuleAction, name: String) -> Option<FirewallRule> {
    let mut rest = line.split_whitespace().skip(1).peekable();
    let (mut direction, mut family) = (RuleDirection::Any, None);
    let (mut protocol, mut ports, mut addresses) = (None, Vec::new(), Vec::new());
    while let Some(word) = rest.next() {
        match word {
            "in" => direction = RuleDirection::In,
            "out" => direction = RuleDirection::Out,
            "inet" => family = Some("Any IPv4 address"),
            "inet6" => family = Some("Any IPv6 address"),
            "proto" => protocol = Some(pf_value(&mut rest)?),
            "from" | "to" => {
                addresses.push((word, pf_value(&mut rest)?));
                if rest.next_if_eq(&"port").is_some() {
                    let side = if word == "from" { "from port" } else { "port" };
                    ports.push(format!("{side} {}", pf_port(&mut rest)?));
                }
            }
            // How it answers what it blocks, its log and its place among the others change nothing about what it is for.
            "drop" | "return" | "return-rst" | "log" | "quick" | "all" => {}
            // What pfctl adds to every rule that says nothing else.
            "flags" => {
                rest.next_if(|of| matches!(*of, "S/SA" | "any"))?;
            }
            "keep" | "no" => {
                rest.next_if_eq(&"state")?;
            }
            _ => return None,
        }
    }
    let named = addresses.iter().any(|(_, of)| of != "any");
    let addresses: Vec<_> = addresses.iter().map(|(side, of)| format!("{side} {of}")).collect();
    let addresses = if named {
        Some(addresses.join(" "))
    } else {
        family.map(String::from)
    };
    Some(FirewallRule {
        ports: Reading::Available((!ports.is_empty()).then(|| clip(&ports.join("; ")))),
        addresses: Reading::Available(addresses.map(|a| clip(&a))),
        protocol: Reading::Available(protocol),
        ..FirewallRule::new(RuleSource::Pf, name, direction, action)
    })
}

/// Whether an anchor holds for all traffic: it has no other word than its name. Otherwise its rules hold only for what it names.
fn pf_anchor_is_open(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("anchor") else { return false };
    let rest = rest.trim_start();
    // The name may hold a blank. An anchor inside another one can have no name.
    let rest = match rest.strip_prefix('"') {
        Some(name) => name.split_once('"').map(|(_, rest)| rest),
        None => Some(rest),
    };
    rest.is_some_and(|rest| rest.split_whitespace().all(|word| matches!(word, "all" | "{")))
}

/// Lines of `pfctl -s rules` that filter nothing: they lead to rules, tidy packets or slow them down, or say something about pfctl.
const PF_OTHER_LINES: [&str; 9] = [
    "anchor",
    "no",
    "scrub",
    "scrub-anchor",
    "dummynet",
    "dummynet-anchor",
    "set",
    "No",
    "ALTQ",
];

/// `pfctl -a '*' -s rules`: one rule per line, those of an anchor in a block of braces, and how many rules are not understood or stand in
/// a block that holds only for some traffic.
///
/// Empty is an answer: `pfctl` prints nothing without rules, and every line that is not understood is counted.
pub fn parse_pf_rules(text: &str) -> (Vec<FirewallRule>, u32) {
    let (mut out, mut left_out) = (Vec::new(), 0_u32);
    // For each block around this line, whether its rules hold for all traffic.
    let mut blocks: Vec<bool> = Vec::new();
    for line in text.lines().take(MAX_ITEMS).map(str::trim) {
        let first = line.split_whitespace().next();
        let action = match first {
            None => continue,
            Some("}") => {
                blocks.pop();
                continue;
            }
            Some("pass") => Some(RuleAction::Allow),
            Some("block") => Some(RuleAction::Block),
            Some(other) if PF_OTHER_LINES.contains(&other) => {
                if line.ends_with('{') {
                    blocks.push(blocks.last() != Some(&false) && pf_anchor_is_open(line));
                }
                continue;
            }
            Some(_) => None,
        };
        let place = out.len() + left_out as usize + 1;
        let holds = blocks.last() != Some(&false);
        match action
            .filter(|_| holds)
            .and_then(|action| pf_rule(line, action, format!("pf rule {place}")))
        {
            Some(rule) => out.push(rule),
            None => left_out = left_out.saturating_add(1),
        }
    }
    (out, left_out)
}

/// `pfctl -s info` plus `pfctl -a '*' -s rules` as a view.
pub fn pf_view(info: &str, rules: &str) -> Result<FirewallSource, FirewallParseError> {
    if rules.len() > MAX_PF_BYTES {
        return Err(FirewallParseError::TooLarge);
    }
    let enabled = parse_pf_status(info).ok_or_else(|| FirewallParseError::Unrecognised(first_line(info)))?;
    let (listed, left_out) = parse_pf_rules(rules);
    let mut v = FirewallSource::new(RuleSource::Pf)
        .with_rules(listed)
        .leaving_out(Some(left_out), NOT_UNDERSTOOD);
    if rules.lines().nth(MAX_ITEMS).is_some() {
        v = v.leaving_out(None, TOO_LONG);
    }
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
    let known: Option<Vec<String>> = items.iter().map(nft_text).collect();
    Some(clip(&known?.join(",")))
}

/// What a rule of nftables is for the list.
enum NftRule {
    /// Its every condition is understood.
    Is(Box<FirewallRule>),
    /// It decides nothing by itself: it counts, logs, or leads to another chain.
    DecidesNothing,
    NotUnderstood,
}

/// Reads one rule. The statements and expressions are those of libnftables-json(5).
fn nft_rule(r: &Value, direction: RuleDirection) -> NftRule {
    let (mut ports, mut addresses, mut protocol) = (Vec::new(), Vec::new(), None);
    let (mut verdict, mut leads_on, mut odd) = (None, false, false);
    for statement in r["expr"].as_array().map_or(&[][..], Vec::as_slice) {
        let one = statement.as_object().and_then(|o| o.iter().next());
        match one.map(|(what, how)| (what.as_str(), how)) {
            Some(("accept", _)) => verdict = Some(RuleAction::Allow),
            Some(("drop" | "reject", _)) => verdict = Some(RuleAction::Block),
            Some(("jump" | "goto", _)) => leads_on = true,
            Some(("counter" | "log", _)) => {}
            Some(("match", how)) => match nft_match(how) {
                Some(NftMatch::Port(of, port)) => {
                    ports.push(port);
                    protocol = Some(of);
                }
                Some(NftMatch::Address(address)) => addresses.push(address),
                None => odd = true,
            },
            _ => odd = true,
        }
    }
    let action = match verdict {
        _ if leads_on => return NftRule::DecidesNothing,
        None if !odd => return NftRule::DecidesNothing,
        Some(action) if !odd => action,
        _ => return NftRule::NotUnderstood,
    };
    if addresses.is_empty() {
        addresses.extend(match r["family"].as_str() {
            Some("ip") => Some("Any IPv4 address".to_string()),
            Some("ip6") => Some("Any IPv6 address".to_string()),
            _ => None,
        });
    }
    let (table, chain) = (r["table"].as_str().unwrap_or("?"), r["chain"].as_str().unwrap_or("?"));
    let name = clip(&format!("{table} {chain} #{}", r["handle"]));
    let all = |named: Vec<String>| Reading::Available((!named.is_empty()).then(|| clip(&named.join("; "))));
    NftRule::Is(Box::new(FirewallRule {
        ports: all(ports),
        addresses: all(addresses),
        protocol: Reading::Available(protocol),
        ..FirewallRule::new(RuleSource::Nftables, name, direction, action)
    }))
}

enum NftMatch {
    /// Its protocol, and the words.
    Port(String, String),
    Address(String),
}

/// A condition on ports or addresses that says "is one of these". `None` for every other one.
fn nft_match(of: &Value) -> Option<NftMatch> {
    if of["op"].as_str() != Some("==") {
        return None;
    }
    let left = &of["left"]["payload"];
    let (protocol, field) = (left["protocol"].as_str()?, left["field"].as_str()?);
    let value = nft_text(&of["right"])?;
    match (protocol, field) {
        ("tcp" | "udp" | "sctp" | "dccp" | "udplite", "dport" | "sport") => {
            Some(NftMatch::Port(protocol.into(), format!("{protocol} {field} {value}")))
        }
        ("ip" | "ip6", "saddr" | "daddr") => Some(NftMatch::Address(format!("{field} {value}"))),
        _ => None,
    }
}

/// The chains that this leads to.
fn nft_targets<'a>(v: &'a Value, into: &mut Vec<&'a str>) {
    match v {
        Value::Object(o) => {
            for (name, inside) in o {
                if name == "jump" || name == "goto" {
                    into.extend(inside["target"].as_str());
                } else {
                    nft_targets(inside, into);
                }
            }
        }
        Value::Array(all) => all.iter().for_each(|inside| nft_targets(inside, into)),
        _ => {}
    }
}

/// What several chains at the same place say together: traffic has to pass all of them, so one that blocks decides, and one that is not
/// known leaves it open.
fn nft_together(one: Reading<Option<RuleAction>>, other: Reading<Option<RuleAction>>) -> Reading<Option<RuleAction>> {
    let blocks = Reading::Available(Some(RuleAction::Block));
    match (one, other) {
        (a, b) if a == blocks || b == blocks => blocks,
        (Reading::Unavailable(why), _) | (_, Reading::Unavailable(why)) => Reading::Unavailable(why),
        (Reading::Available(None), b) => b,
        (a, _) => a,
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

/// Whether nftables filters. It has no switch, so nobody can say "off": it counts as on when a chain or a rule blocks something.
fn nft_filters(v: &FirewallSource, a_rule_blocks: bool) -> Reading<bool> {
    let defaults = [&v.default_in, &v.default_out];
    if a_rule_blocks || defaults.iter().any(|p| p.value() == Some(&Some(RuleAction::Block))) {
        return Reading::Available(true);
    }
    if !v.left_out.is_empty() {
        return Reading::unavailable("nftables has no switch, and Dyno can't show the rules that it has.");
    }
    let unknown = defaults.into_iter().find_map(|p| p.unavailable_reason());
    Reading::unavailable(unknown.unwrap_or("nftables has no switch, and Dyno finds no rule and no default that blocks something."))
}

/// A chain of one table: its family, its table and its name.
type NftChain<'a> = (&'a str, &'a str, &'a str);

fn nft_chain<'a>(of: &'a Value, name: &str) -> Option<NftChain<'a>> {
    Some((of["family"].as_str()?, of["table"].as_str()?, of[name].as_str()?))
}

/// `nft -j list ruleset` as a view: the rules of the chains that filter what comes in, goes out or is passed on, and their policies.
/// Chains for other work, such as `nat`, filter nothing. The rules of a chain that is reached only from another rule are counted.
pub fn parse_nft(json: &str) -> Result<FirewallSource, FirewallParseError> {
    if json.len() > MAX_NFT_BYTES {
        return Err(FirewallParseError::TooLarge);
    }
    let v: Value = serde_json::from_str(json).map_err(|_| FirewallParseError::Unrecognised(first_line(json)))?;
    let items = v["nftables"]
        .as_array()
        .ok_or_else(|| FirewallParseError::Unrecognised(first_line(json)))?;
    let of_kind = |kind: &'static str| items.iter().take(MAX_ITEMS).filter_map(move |item| item.get(kind));
    let mut view = FirewallSource::new(RuleSource::Nftables);
    let mut filters: Vec<(NftChain<'_>, RuleDirection)> = Vec::new();
    // Those that filter at a place that the list doesn't have, such as `prerouting`, or in a bridge.
    let mut others = HashSet::new();
    for chain in of_kind("chain") {
        let of_the_internet = matches!(chain["family"].as_str(), Some("ip" | "ip6" | "inet"));
        if chain["type"].as_str() != Some("filter") {
            continue;
        }
        let (direction, default) = match chain["hook"].as_str() {
            Some("input") if of_the_internet => (RuleDirection::In, Some(&mut view.default_in)),
            Some("output") if of_the_internet => (RuleDirection::Out, Some(&mut view.default_out)),
            Some("forward") if of_the_internet => (RuleDirection::Any, None),
            _ => {
                others.extend(nft_chain(chain, "name"));
                continue;
            }
        };
        if let Some(default) = default {
            *default = nft_together(default.clone(), nft_policy(&chain["policy"]));
        }
        filters.extend(nft_chain(chain, "name").map(|chain| (chain, direction)));
    }
    let filters: HashMap<_, _> = filters.into_iter().collect();
    let all: Vec<_> = of_kind("rule").filter_map(|rule| Some((nft_chain(rule, "chain")?, rule))).collect();
    let reached = nft_reached(&all, filters.keys().chain(&others).copied().collect());
    let (mut rules, mut not_understood, mut elsewhere, mut other_places) = (Vec::new(), 0_u32, 0_u32, 0_u32);
    for (chain, rule) in &all {
        let direction = filters.get(chain).copied();
        match nft_rule(rule, direction.unwrap_or(RuleDirection::Any)) {
            NftRule::DecidesNothing => {}
            _ if others.contains(chain) => other_places += 1,
            _ if direction.is_none() => elsewhere += u32::from(reached.contains(chain)),
            NftRule::Is(rule) => rules.push(*rule),
            NftRule::NotUnderstood => not_understood += 1,
        }
    }
    let a_rule_blocks = rules.iter().any(|r| r.action == Reading::Available(RuleAction::Block));
    let mut view = view
        .with_rules(rules)
        .leaving_out(Some(not_understood), NOT_UNDERSTOOD)
        .leaving_out(Some(elsewhere), "Such a rule holds only when another one leads to it.")
        .leaving_out(
            Some(other_places),
            "They filter at a place that Dyno does not list, such as before the routing.",
        );
    if items.len() > MAX_ITEMS {
        view = view.leaving_out(None, TOO_LONG);
    }
    view.states.push(ProfileState {
        profile: FirewallProfile::All,
        enabled: nft_filters(&view, a_rule_blocks),
    });
    Ok(view)
}

/// Every chain that traffic comes to, from these on.
fn nft_reached<'a>(rules: &[(NftChain<'a>, &'a Value)], from: HashSet<NftChain<'a>>) -> HashSet<NftChain<'a>> {
    let mut leads: HashMap<NftChain<'a>, Vec<&'a str>> = HashMap::new();
    for (chain, rule) in rules {
        nft_targets(&rule["expr"], leads.entry(*chain).or_default());
    }
    let mut next: Vec<_> = from.iter().copied().collect();
    let mut reached = from;
    while let Some(chain) = next.pop() {
        for target in leads.get(&chain).into_iter().flatten() {
            let to = (chain.0, chain.1, *target);
            if reached.insert(to) {
                next.push(to);
            }
        }
    }
    reached
}

// ---------------------------------------------------------------- Windows

/// The properties of an `INetFwRule` and `INetFwRule3` as COM gives them, for the pure mapping below. A property that Windows would not give is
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
    /// `LocalAppPackageId`: the security identifier of an app package.
    pub package: Reading<String>,
    /// `LocalUserOwner`: the security identifier of an account.
    pub owner: Reading<String>,
    /// `LocalAddresses`; `*` means any.
    pub local_addresses: Reading<String>,
    /// `InterfaceTypes`: "All", or some of "RemoteAccess", "Wireless" and "Lan".
    pub interface_types: Reading<String>,
    /// Whether `Interfaces` names some.
    pub names_interfaces: Reading<bool>,
    /// `IcmpTypesAndCodes`; `*` means any.
    pub icmp_types: Reading<String>,
    /// Whether `SecureFlags` or one of the lists of authorised accounts and computers asks who the other side is.
    pub asks_identity: Reading<bool>,
    /// Whether it is only for some users of this computer.
    pub names_accounts: Reading<bool>,
}

/// All the kinds of network in the mask of `NET_FW_PROFILE_TYPE2`.
fn win_networks(mask: i32) -> Reading<Networks> {
    const ALL: i32 = 0x7fff_ffff;
    if mask != ALL && !(1..=7).contains(&mask) {
        return Reading::unavailable(format!("Windows gave networks that Dyno does not know: {mask}"));
    }
    Reading::Available(Networks {
        domain: mask & 1 != 0,
        private: mask & 2 != 0,
        public: mask & 4 != 0,
    })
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

/// `NET_FW_ACTION` of icftypes.h: 0 block, 1 allow.
pub fn win_action(n: i32) -> Reading<RuleAction> {
    match n {
        0 => Reading::Available(RuleAction::Block),
        1 => Reading::Available(RuleAction::Allow),
        _ => Reading::unavailable(format!("Windows gave an action that Dyno does not know: {n}")),
    }
}

/// `NET_FW_RULE_DIRECTION` of icftypes.h: 1 in, 2 out.
fn win_direction(n: i32) -> Reading<RuleDirection> {
    match n {
        1 => Reading::Available(RuleDirection::In),
        2 => Reading::Available(RuleDirection::Out),
        _ => Reading::unavailable(format!("Windows gave a direction that Dyno does not know: {n}")),
    }
}

/// Everything that a rule asks for beside what has a field of its own. One that could not be read leaves all of it not known.
fn win_limits(r: &RawWinRule) -> Result<Vec<RuleLimit>, String> {
    fn read<T: Clone>(of: &Reading<T>) -> Result<T, String> {
        match of {
            Reading::Available(v) => Ok(v.clone()),
            Reading::Unavailable(why) => Err(why.clone()),
        }
    }
    let types = read(&win_named(&r.interface_types))?.filter(|t| !t.eq_ignore_ascii_case("all"));
    let texts = [
        read(&win_named(&r.owner))?.map(RuleLimit::Account),
        read(&win_named(&r.local_addresses))?.map(RuleLimit::LocalAddresses),
        types.map(RuleLimit::InterfaceTypes),
        read(&win_named(&r.icmp_types))?.map(RuleLimit::IcmpTypes),
        read(&r.names_interfaces)?.then_some(RuleLimit::Interfaces),
        read(&r.asks_identity)?.then_some(RuleLimit::Identity),
        read(&r.names_accounts)?.then_some(RuleLimit::LocalAccounts),
    ];
    Ok(texts.into_iter().flatten().collect())
}

/// Maps one Windows rule.
pub fn map_windows_rule(r: &RawWinRule) -> FirewallRule {
    FirewallRule {
        name: match &r.name {
            Reading::Available(n) => clip(n),
            Reading::Unavailable(_) => "(name not known)".into(),
        },
        direction: r.direction.clone().and_then(win_direction),
        action: r.action.clone().and_then(win_action),
        enabled: r.enabled.clone(),
        program: win_named(&r.application),
        ports: win_ports(&r.local_ports, &r.remote_ports),
        addresses: win_named(&r.addresses),
        networks: r.profiles.clone().and_then(win_networks),
        source: RuleSource::WindowsFirewall,
        group: win_named(&r.group),
        service: win_named(&r.service),
        protocol: r.protocol.clone().and_then(win_protocol),
        package: win_named(&r.package),
        limits: Reading::from_result(win_limits(r)),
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
            package: open(),
            owner: open(),
            local_addresses: Reading::Available("*".into()),
            interface_types: Reading::Available("All".into()),
            names_interfaces: Reading::Available(false),
            icmp_types: open(),
            asks_identity: Reading::Available(false),
            names_accounts: Reading::Available(false),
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
    fn listed(v: &FirewallSource) -> &[FirewallRule] {
        v.rules.value().unwrap()
    }
    fn left_out(v: &FirewallSource) -> Vec<(Option<u32>, &str)> {
        v.left_out.iter().map(|l| (l.count, l.why.as_str())).collect()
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
        assert_eq!(v.rule_count, said(2));
        assert!(
            matches!(left_out(&v)[..], [(Some(1), why)] if why.contains("does not say")),
            "an app without a verdict"
        );
        assert_eq!(
            (listed(&v)[0].name.as_str(), &listed(&v)[0].action),
            ("Example Sync", &said(RuleAction::Allow))
        );
        assert_eq!(
            (&listed(&v)[1].program, &listed(&v)[1].action),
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
        assert_eq!(
            (v.rules, v.rule_count),
            (unread(), unread()),
            "not one of them says that there is none"
        );
        let read = alf_view(on, text("Block all DISABLED!"), text("Stealth mode disabled"), text("")).unwrap();
        assert!(
            read.rules.value().is_none() && read.rule_count.value().is_none(),
            "no head, so nobody knows"
        );
        let of = |apps: &str| alf_view(on, unread(), unread(), text(apps)).unwrap();
        let none = of("ALF: total number of apps = 0 \n");
        assert_eq!(
            (none.rules, none.rule_count, none.left_out),
            (said(vec![]), said(0), vec![]),
            "read, and there are none"
        );
        // A macOS that writes the lines in another way.
        let other = of(&APPS.replace(" :  ", " -> "));
        assert_eq!((&other.rule_count, other.left_out[0].count), (&said(0), Some(3)));
    }

    // The forms are those of `pfctl -s rules` for rules of the grammar in pf.conf(5).
    const PF: &str = "No ALTQ support in kernel\nscrub-anchor \"com.apple/*\" all fragment reassemble\nblock drop in all\n\
pass out all flags S/SA keep state\npass in quick inet proto tcp from 192.0.2.0/24 to any port = ssh flags S/SA keep state\n\
block drop in quick inet6 proto udp from any to { 2001:db8::1 2001:db8::2 } port 5000:5353\nanchor \"com.apple/*\" all\n";

    #[test]
    fn pf_rules_keep_direction_action_ports_and_addresses() {
        let (rules, left_out) = parse_pf_rules(PF);
        assert_eq!((rules.len(), left_out), (4, 0));
        assert_eq!(
            (&rules[0].direction, &rules[0].action, &rules[0].addresses),
            (&said(RuleDirection::In), &said(RuleAction::Block), &said(None))
        );
        assert_eq!(rules[1].direction, said(RuleDirection::Out));
        assert_eq!(rules[2].addresses, names("from 192.0.2.0/24 to any"));
        assert_eq!(rules[2].ports, names("port ssh"));
        assert_eq!(rules[2].protocol, names("tcp"));
        assert_eq!(rules[3].addresses, names("from any to { 2001:db8::1 2001:db8::2 }"));
        assert_eq!(rules[3].ports, names("port 5000:5353"));
        assert!(rules.iter().all(|r| r.source == RuleSource::Pf && r.name.starts_with("pf rule ")));
        let v = pf_view("Status: Enabled for 1 days 02:03:04   Debug: Urgent\n", PF).unwrap();
        assert_eq!(v.states[0].enabled, said(true));
        assert_eq!(pf_view("Status: Disabled\n", "").unwrap().states[0].enabled, said(false));
        assert!(pf_view("pfctl: /dev/pf: Permission denied", "").is_err());
    }

    /// Each of these conditions stands in the grammar of pf.conf(5). A rule without its condition would say more, or the opposite.
    #[test]
    fn a_pf_rule_with_a_condition_that_is_not_understood_is_counted_and_not_shown() {
        for odd in [
            "block drop in proto tcp from any to any port != 22",
            "pass in proto tcp from any to any port 1024 >< 2048",
            "pass in proto tcp from any to any port > 1023",
            "block drop in from ! 192.0.2.1 to any",
            "block drop in from { 192.0.2.1 !192.0.2.2 } to any",
            "pass in quick on en0 all flags S/SA keep state",
            "pass out proto tcp all user = 501 keep state",
            "pass in inet proto icmp all icmp-type echoreq keep state",
            "pass in proto tcp all flags S/SAFR keep state",
            "pass in all keep state (max 10)",
            "pass in all probability 20%",
            "pass in all tagged GREEN",
            "pass in from any to",
        ] {
            let v = pf_view("Status: Enabled", &format!("{odd}\nblock drop in all\n")).unwrap();
            assert_eq!(
                (v.rule_count.clone(), left_out(&v)),
                (said(1), vec![(Some(1), NOT_UNDERSTOOD)]),
                "{odd}"
            );
            assert_eq!(listed(&v)[0].name, "pf rule 2", "the place in pf's own list");
        }
        let only_one_family = parse_pf_rules("block drop in inet6 all").0;
        assert_eq!(only_one_family[0].addresses, names("Any IPv6 address"));
    }

    /// The form is that of pfctl(8), `-a '*'`: the rules of an anchor stand in braces after its line.
    #[test]
    fn rules_of_a_pf_anchor_hold_only_where_the_anchor_holds() {
        let text = "block drop in all\nanchor \"my own\" all {\n  pass in proto tcp from any to any port = 22\n  anchor all {\n    \
                    pass out all\n  }\n}\nanchor \"vpn\" on utun3 all {\n  pass all\n  anchor \"in it\" all {\n    pass in all\n  }\n}\n\
                    scrub-anchor \"x\" all fragment reassemble {\n  scrub in all\n}\nblock drop out all\n";
        let (rules, left_out) = parse_pf_rules(text);
        let places: Vec<_> = rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(places, ["pf rule 1", "pf rule 2", "pf rule 3", "pf rule 6"]);
        assert_eq!(left_out, 2, "those of the VPN");
        assert_eq!(
            parse_pf_rules("deny in all\nblock drop in all\n").1,
            1,
            "a word that pf did not have before"
        );
    }

    /// The structures are those of libnftables-json(5); the rule for port 22 is the one of its section "Command objects".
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
        assert_eq!(
            (&v.rule_count, left_out(&v)),
            (&said(2), vec![]),
            "nothing leads to the other chain"
        );
        let rules = listed(&v);
        assert_eq!(
            (&rules[0].direction, &rules[0].action),
            (&said(RuleDirection::In), &said(RuleAction::Allow))
        );
        assert_eq!((&rules[0].ports, &rules[0].protocol), (&names("tcp dport 22"), &names("tcp")));
        assert_eq!(
            (&rules[1].action, &rules[1].addresses),
            (&said(RuleAction::Block), &names("saddr 198.51.100.0/24"))
        );
    }

    /// A table of nftables: its base chains as (name, type, hook, policy), its other chains, and its rules as (chain, expressions).
    fn nft(chains: &[(&str, &str, &str, &str)], rules: &[(&str, &str)]) -> FirewallSource {
        let chain = |(name, kind, hook, policy): &(&str, &str, &str, &str)| {
            format!(
                r#"{{"chain":{{"family":"inet","table":"t","name":"{name}","type":"{kind}","hook":"{hook}","prio":0,"policy":"{policy}"}}}}"#
            )
        };
        let rule = |(at, (chain, expr)): (usize, &(&str, &str))| {
            format!(r#"{{"rule":{{"family":"inet","table":"t","chain":"{chain}","handle":{at},"expr":[{expr}]}}}}"#)
        };
        let all: Vec<_> = chains.iter().map(chain).chain(rules.iter().enumerate().map(rule)).collect();
        parse_nft(&format!(r#"{{"nftables":[{}]}}"#, all.join(","))).unwrap()
    }

    /// Without its condition each of these would look open to everybody, or say the opposite.
    #[test]
    fn an_nft_rule_with_a_condition_that_is_not_understood_is_counted_and_not_shown() {
        const DPORT: &str = r#"{"payload":{"protocol":"tcp","field":"dport"}}"#;
        let port = |op: &str, right: &str| format!(r#"{{"match":{{"op":"{op}","left":{DPORT},"right":{right}}}}},{{"drop":null}}"#);
        let is = |left: &str, right: &str| format!(r#"{{"match":{{"op":"==","left":{left},"right":{right}}}}},{{"accept":null}}"#);
        for odd in [
            port("!=", "22"),
            port("<", "1024"),
            port("==", r#"{"set":[22,{"map":7}]}"#),
            r#"{"match":{"op":"in","left":{"ct":{"key":"state"}},"right":["established","related"]}},{"accept":null}"#.into(),
            is(r#"{"meta":{"key":"iif"}}"#, r#""lo""#),
            is(r#"{"payload":{"protocol":"ether","field":"saddr"}}"#, r#""02:00:5e:10:00:01""#),
            is(r#"{"payload":{"base":"th","offset":16,"len":16}}"#, "22"),
            r#"{"limit":{"rate":5,"per":"second"}},{"accept":null}"#.into(),
            r#"{"vmap":{"key":{"ct":{"key":"state"}},"data":{"set":[["established",{"accept":null}]]}}}"#.into(),
            r#"{"xt":{"type":"target","name":"REJECT"}}"#.into(),
        ] {
            let v = nft(&[("in", "filter", "input", "accept")], &[("in", &odd), ("in", r#"{"drop":null}"#)]);
            assert_eq!(
                (v.rule_count.clone(), left_out(&v)),
                (said(1), vec![(Some(1), NOT_UNDERSTOOD)]),
                "{odd}"
            );
        }
        let v = nft(&[("in", "filter", "input", "accept")], &[("in", &port("==", r#"{"set":[22,80]}"#))]);
        assert_eq!((&listed(&v)[0].ports, left_out(&v)), (&names("tcp dport 22,80"), vec![]));
        let of = |n: usize| {
            let many = vec!["22"; n].join(",");
            let v = nft(
                &[("in", "filter", "input", "accept")],
                &[("in", &port("==", &format!(r#"{{"set":[{many}]}}"#)))],
            );
            listed(&v)[0].ports.value().cloned().flatten().unwrap()
        };
        assert_eq!(of(40).matches("22").count(), 40);
        assert!(of(400).ends_with('…'), "a list that was cut says so");
    }

    /// `ufw` and Docker have their rules in chains that the first ones lead to.
    #[test]
    fn nft_rules_behind_a_jump_are_counted_and_the_state_is_not_off() {
        const JUMP: &str = r#"{"jump":{"target":"mine"}}"#;
        let rules = [
            ("in", JUMP),
            ("mine", r#"{"accept":null}"#),
            ("mine", r#"{"goto":{"target":"deeper"}}"#),
            ("deeper", r#"{"drop":null}"#),
            // It leads back, which must end.
            ("deeper", JUMP),
            ("unused", r#"{"drop":null}"#),
        ];
        let v = nft(&[("in", "filter", "input", "accept")], &rules);
        assert_eq!((&v.rule_count, listed(&v).len()), (&said(0), 0));
        assert!(matches!(left_out(&v)[..], [(Some(2), why)] if why.contains("leads to it")), "{v:?}");
        assert!(v.states[0].enabled.unavailable_reason().is_some(), "{v:?}");
        // One that only changes addresses leads to it: that filters nothing.
        let v = nft(&[("in", "nat", "input", "accept")], &rules);
        assert_eq!(left_out(&v), []);
    }

    /// firewalld and Docker can filter there too.
    #[test]
    fn nft_filters_at_other_places_are_counted() {
        for other in [
            ("other", "filter", "prerouting", "accept"),
            ("other", "filter", "ingress", "accept"),
        ] {
            let rules = [("other", r#"{"drop":null}"#), ("in", r#"{"accept":null}"#)];
            let v = nft(&[("in", "filter", "input", "drop"), other], &rules);
            assert_eq!((&v.rule_count, listed(&v).len()), (&said(1), 1));
            assert!(matches!(left_out(&v)[..], [(Some(1), why)] if why.contains("a place")), "{v:?}");
        }
        let bridge = parse_nft(&NFT.replace(r#""family":"inet""#, r#""family":"bridge""#)).unwrap();
        assert!(
            matches!(left_out(&bridge)[..], [(Some(2), why)] if why.contains("a place")),
            "{bridge:?}"
        );
    }

    /// Which chains say what happens with the rest. "Off" is never said, because nftables has no switch.
    #[test]
    fn nft_defaults_come_from_every_filter_chain_and_block_wins() {
        let (allow, block) = (Some(Some(RuleAction::Allow)), Some(Some(RuleAction::Block)));
        let filter = |policy| ("a", "filter", "input", policy);
        let nat = |policy| ("n", "nat", "input", policy);
        for (chains, default_in, on) in [
            (vec![nat("accept"), filter("drop")], block, Some(true)),
            (vec![nat("drop"), filter("accept")], allow, None),
            (vec![nat("accept")], Some(None), None),
            (vec![filter("accept"), ("b", "filter", "input", "drop")], block, Some(true)),
            (vec![filter("drop"), ("b", "filter", "input", "accept")], block, Some(true)),
            (vec![filter("mystery"), ("b", "filter", "input", "accept")], None, None),
            (vec![filter("mystery"), ("b", "filter", "input", "drop")], block, Some(true)),
            (vec![], Some(None), None),
        ] {
            let v = nft(&chains, &[]);
            assert_eq!(v.default_in.value().copied(), default_in, "{chains:?}");
            assert_eq!(v.states[0].enabled.value().copied(), on, "{chains:?}");
        }
        for (rule, on) in [(r#"{"accept":null}"#, None), (r#"{"drop":null}"#, Some(true))] {
            let v = nft(&[filter("accept")], &[("a", rule)]);
            assert_eq!(v.states[0].enabled.value().copied(), on, "{rule}");
        }
        let v = nft(&[filter("accept")], &[]);
        assert!(v.states[0].enabled.unavailable_reason().unwrap().contains("no switch"));
    }

    /// Of a table for one family only, a rule without an address is not for every address.
    #[test]
    fn an_nft_rule_of_one_family_says_so() {
        for (family, says) in [
            ("inet", said(None)),
            ("ip", names("Any IPv4 address")),
            ("ip6", names("Any IPv6 address")),
        ] {
            let v = parse_nft(&NFT.replace(r#""family":"inet""#, &format!(r#""family":"{family}""#))).unwrap();
            assert_eq!(listed(&v)[0].addresses, says, "{family}");
        }
        let bridge = parse_nft(&NFT.replace(r#""family":"inet""#, r#""family":"bridge""#)).unwrap();
        assert_eq!((listed(&bridge).len(), &bridge.default_in), (0, &said(None)));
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
                assert_eq!(v.rule_count, said(0));
            }
        }
        assert_eq!((parse_pf_rules("block").0.len(), parse_pf_rules("pass in port").1), (1, 1));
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
                // Without its head the list of apps is not known.
                let rules = v.rules.value().map_or(&[][..], Vec::as_slice);
                assert!(rules.len() <= dyno_core::firewall::MAX_FIREWALL_RULES && rules.iter().all(|r| r.name.chars().count() <= 256));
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
        assert_eq!((r.direction, r.action), (said(RuleDirection::Out), said(RuleAction::Allow)));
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
            (all.networks, all.action, all.direction),
            (said(Networks::ALL), said(RuleAction::Block), said(RuleDirection::In))
        );
    }

    /// Windows makes such rules for its Store apps: without the package each looks open to every program.
    #[test]
    fn a_windows_rule_keeps_every_limit_that_it_has() {
        let open = map_windows_rule(&win_rule("a"));
        assert_eq!((open.package, open.limits), (said(None), said(vec![])));
        let r = map_windows_rule(&RawWinRule {
            package: text("S-1-15-2-1"),
            owner: text("S-1-5-21-1"),
            local_addresses: text("192.0.2.1"),
            interface_types: text("Wireless,Lan"),
            names_interfaces: said(true),
            icmp_types: text("8:*"),
            asks_identity: said(true),
            names_accounts: said(true),
            ..win_rule("a")
        });
        assert_eq!(r.package, names("S-1-15-2-1"));
        let limits = vec![
            RuleLimit::Account("S-1-5-21-1".into()),
            RuleLimit::LocalAddresses("192.0.2.1".into()),
            RuleLimit::InterfaceTypes("Wireless,Lan".into()),
            RuleLimit::IcmpTypes("8:*".into()),
            RuleLimit::Interfaces,
            RuleLimit::Identity,
            RuleLimit::LocalAccounts,
        ];
        assert_eq!(r.limits, said(limits));
    }

    /// The mask is `NET_FW_PROFILE_TYPE2` of icftypes.h: 1 domain, 2 private, 4 public, 0x7FFFFFFF all.
    #[test]
    fn a_windows_rule_holds_in_all_the_networks_of_its_mask() {
        for (mask, domain, private, public) in [
            (1, true, false, false),
            (2, false, true, false),
            (3, true, true, false),
            (4, false, false, true),
            (5, true, false, true),
            (6, false, true, true),
            (7, true, true, true),
            (0x7fff_ffff, true, true, true),
        ] {
            let wanted = Networks { domain, private, public };
            assert_eq!(win_networks(mask), said(wanted), "{mask}");
        }
        for odd in [0, 8, 10, -1] {
            assert!(win_networks(odd).unavailable_reason().unwrap().contains(&odd.to_string()));
        }
    }

    /// Reading failed: which answer, one row per property of a Windows rule. Never "off", "allow", "any program" or "every port".
    #[test]
    fn a_property_windows_would_not_give_is_not_known_and_only_that_one() {
        type Spoil = fn(&mut RawWinRule);
        let rows: [(&str, Spoil); 19] = [
            ("direction", |r| r.direction = unread()),
            ("action", |r| r.action = unread()),
            ("enabled", |r| r.enabled = unread()),
            ("networks", |r| r.profiles = unread()),
            ("program", |r| r.application = unread()),
            ("ports", |r| r.local_ports = unread()),
            ("ports", |r| r.remote_ports = unread()),
            ("addresses", |r| r.addresses = unread()),
            ("group", |r| r.group = unread()),
            ("service", |r| r.service = unread()),
            ("protocol", |r| r.protocol = unread()),
            ("package", |r| r.package = unread()),
            ("limits", |r| r.owner = unread()),
            ("limits", |r| r.local_addresses = unread()),
            ("limits", |r| r.interface_types = unread()),
            ("limits", |r| r.names_interfaces = unread()),
            ("limits", |r| r.icmp_types = unread()),
            ("limits", |r| r.asks_identity = unread()),
            ("limits", |r| r.names_accounts = unread()),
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
        let new = map_windows_rule(&RawWinRule {
            action: said(7),
            direction: said(8),
            ..win_rule("a")
        });
        assert!(new.action.unavailable_reason().unwrap().contains('7'), "not allowed");
        assert!(new.direction.unavailable_reason().unwrap().contains('8'));
    }
}
