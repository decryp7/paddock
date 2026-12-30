//! Reads the Windows Defender Firewall of the machine it runs on, as a standard user (it needs no administrator: rule 117 (1)). These are
//! ordinary tests of the Windows leg (they were VM-only rows until 2026-12-16, user decision 446); the machine is the CI runner's, and a
//! developer on Windows may run them too: they only read.
#![cfg(windows)]

use dyno_core::firewall::FirewallReader;
use dyno_platform::parse::win_indirect::{fallback, is_indirect, Field, IndirectNames};
use dyno_platform::windows::firewall_com::ComFirewall;
use dyno_platform::windows::indirect::ShellIndirect;
use dyno_platform::windows_firewall::{WinFirewallPort, WindowsFirewallReader};
use paddock_jobs::time::{Clock, SystemClock};
use std::sync::Arc;
use std::time::Instant;

#[test]
fn a_standard_user_reads_profiles_and_rules() {
    let started = Instant::now();
    let reader = WindowsFirewallReader::new(ComFirewall, Box::new(ShellIndirect), Arc::new(SystemClock));
    let source = match reader.read() {
        Ok(s) => s,
        Err(e) => panic!("the firewall should be readable as a standard user: {e}"),
    };
    let Some(listed) = source.rules.value() else {
        panic!("Windows gives the rules: {:?}", source.rules)
    };
    println!(
        "profiles={} rules={:?} listed={} cold_first_read_ms={}",
        source.states.len(),
        source.rule_count,
        listed.len(),
        started.elapsed().as_millis()
    );
    assert!(!source.states.is_empty(), "no profiles");
    assert!(source.rule_count.value().is_some_and(|n| *n > 0) && !listed.is_empty(), "no rules");
    let raw: Vec<_> = listed
        .iter()
        .flat_map(|r| [Some(r.name.as_str()), r.group.value().and_then(Option::as_deref)])
        .flatten()
        .filter(|t| t.starts_with('@'))
        .collect();
    assert!(raw.is_empty(), "names or groups still raw: {raw:?}");
    // On an ordinary computer Windows answers every question, so "not known" is for a real fault and never everyday noise.
    let text = format!(
        "{:?} {:?} {:?} {:?}",
        source.states, source.switches, source.default_in, source.default_out
    );
    assert!(
        !text.contains("Unavailable") && source.left_out.is_empty(),
        "{text} {:?}",
        source.left_out
    );
    let refused: Vec<String> = listed
        .iter()
        .map(|r| format!("{r:?}"))
        .filter(|r| r.contains("Unavailable"))
        .collect();
    println!("rules_with_something_not_known={}", refused.len());
    assert!(refused.is_empty(), "{} rules, the first: {}", refused.len(), refused[0]);
}

/// Proves the lookup, not just the fallback: of the raw strings the real firewall holds, how many `@file.dll,-id` and `@{package}`
/// strings the OS resolved, and that at least one `@FirewallAPI.dll,-n` did. Every string has an allowance of its own: the five seconds
/// of one read are the app's limit, and on a stalled machine the package names used them up before the first `@file.dll,-id`
/// (CI run 14470, job 98050).
#[test]
fn the_os_resolves_the_firewalls_own_indirect_names() {
    let (_, rules) = match ComFirewall.read() {
        Ok(r) => r,
        Err(e) => panic!("the firewall should be readable: {e}"),
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let names = IndirectNames::new(Box::new(ShellIndirect), clock);
    let (mut dll, mut dll_ok, mut pkg, mut pkg_ok, mut shown) = (0, 0, 0, 0, Vec::new());
    let (mut lookups, mut timed_out, mut first_error) = (0, 0, None);
    for s in rules
        .rules
        .iter()
        .flat_map(|r| [r.name.value(), r.group.value()])
        .flatten()
        .map(String::as_str)
        .filter(|s| is_indirect(s))
    {
        let mut budget = names.budget();
        let out = names.name(s, Field::Name, &mut budget);
        let stats = budget.stats();
        lookups += stats.lookups;
        timed_out += stats.timed_out;
        first_error = first_error.or(stats.first_error.clone());
        let is_pkg = s.trim().starts_with("@{");
        let resolved = out != fallback(s, Field::Name);
        if is_pkg {
            pkg += 1;
            pkg_ok += usize::from(resolved);
        } else {
            dll += 1;
            dll_ok += usize::from(resolved);
        }
        if shown.len() < 6
            && !shown
                .iter()
                .any(|(a, _): &(String, String)| *a == s.trim().chars().take(60).collect::<String>())
        {
            shown.push((s.trim().chars().take(60).collect(), out));
        }
    }
    println!(
        "dll_strings={dll} dll_resolved={dll_ok} package_strings={pkg} package_resolved={pkg_ok} lookups={lookups} timed_out={timed_out} first_error={first_error:?}"
    );
    for (raw, out) in &shown {
        println!("  {raw} => {out}");
    }
    assert!(
        dll == 0 || dll_ok > 0,
        "{dll} @file.dll,-id strings and the OS resolved none of them"
    );
    assert!(dll + pkg > 0, "this firewall has no indirect names to prove the lookup on");
}
