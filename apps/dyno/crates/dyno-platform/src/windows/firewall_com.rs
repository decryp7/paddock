//! The `INetFwPolicy2` COM adapter (ADR 0027 WP-9). Every read runs on a fresh thread that enters a multithreaded apartment, so the
//! caller's apartment never matters; the thread leaves it before it ends. A property that Windows would not give is `Unavailable`
//! with its error (the rule is still listed); only failing to reach the policy object at all is an error. Nothing is logged but counts.
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_must_use, clippy::let_underscore_future, clippy::let_underscore_untyped)
)]

use crate::parse::firewall::{win_action, RawWinRule};
use crate::windows_firewall::{WinFirewallPort, WinProfile, WinRules};
use dyno_core::firewall::{FirewallProfile, MAX_FIREWALL_RULES};
use dyno_core::metrics::Reading;
use dyno_core::ports::PlatformError;
use windows::core::{Interface, BSTR};
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, INetFwRule, INetFwRule3, NetFwPolicy2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC,
    NET_FW_PROFILE_TYPE2,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Variant::VARIANT;

/// Keeps the thread in the apartment until dropped.
struct Apartment;

impl Apartment {
    fn enter() -> Result<Apartment, PlatformError> {
        // SAFETY: called once on a thread this adapter created; paired with `CoUninitialize` in `Drop` only when it succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        hr.ok()
            .map_err(|e| PlatformError::Failed(format!("COM could not start on the firewall thread: {e}")))?;
        Ok(Apartment)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` of `Apartment::enter` on this thread.
        unsafe { CoUninitialize() };
    }
}

/// A property, or why Windows would not give it. Every property is read through this, so a failure never becomes a default.
fn asked<T>(property: windows::core::Result<T>) -> Reading<T> {
    Reading::from_result(property.map_err(|e| format!("Windows would not say: {e}")))
}

fn text(property: windows::core::Result<BSTR>) -> Reading<String> {
    asked(property).map(|b| b.to_string())
}

/// Whether the other side is one of a list of accounts or computers, or `SecureFlags` asks for a protected connection
/// (`NET_FW_AUTHENTICATE_NONE` is 0). `LocalUserAuthorizedList` is about users of this computer, so it isn't asked here.
fn asks_identity(rule: &INetFwRule3) -> windows::core::Result<bool> {
    // SAFETY: `rule` is a live COM interface; each call only reads a property.
    unsafe {
        let lists = [rule.RemoteUserAuthorizedList()?, rule.RemoteMachineAuthorizedList()?];
        Ok(rule.SecureFlags()? != 0 || lists.iter().any(|list| !list.is_empty()))
    }
}

fn profile(policy: &INetFwPolicy2, kind: NET_FW_PROFILE_TYPE2, which: FirewallProfile, current: &Reading<i32>) -> WinProfile {
    // SAFETY: `policy` is a live COM interface owned by this thread; each call only reads a property.
    unsafe {
        WinProfile {
            profile: which,
            enabled: asked(policy.get_FirewallEnabled(kind)).map(|b| b.as_bool()),
            block_all_inbound: asked(policy.get_BlockAllInboundTraffic(kind)).map(|b| b.as_bool()),
            default_in: asked(policy.get_DefaultInboundAction(kind)).and_then(|a| win_action(a.0)),
            default_out: asked(policy.get_DefaultOutboundAction(kind)).and_then(|a| win_action(a.0)),
            current: current.clone().map(|mask| mask & kind.0 != 0),
        }
    }
}

fn raw_rule(rule: &INetFwRule) -> RawWinRule {
    // The newest of the three interfaces, from Windows 8 on.
    let newest = rule.cast::<INetFwRule3>();
    let newest = newest.as_ref().map_err(Clone::clone);
    let is_icmp = |n: i32| matches!(n, 1 | 58);
    // SAFETY: `rule` is a live COM interface; each call only reads a property.
    unsafe {
        RawWinRule {
            name: text(rule.Name()),
            direction: asked(rule.Direction()).map(|d| d.0),
            action: asked(rule.Action()).map(|a| a.0),
            enabled: asked(rule.Enabled()).map(|b| b.as_bool()),
            profiles: asked(rule.Profiles()),
            application: text(rule.ApplicationName()),
            local_ports: text(rule.LocalPorts()),
            remote_ports: text(rule.RemotePorts()),
            addresses: text(rule.RemoteAddresses()),
            group: text(rule.Grouping()),
            service: text(rule.ServiceName()),
            protocol: asked(rule.Protocol()),
            package: text(newest.clone().and_then(|r| r.LocalAppPackageId())),
            owner: text(newest.clone().and_then(|r| r.LocalUserOwner())),
            local_addresses: text(rule.LocalAddresses()),
            interface_types: text(rule.InterfaceTypes()),
            names_interfaces: asked(rule.Interfaces()).map(|named| !named.is_empty()),
            // Only a rule for ICMP has them.
            icmp_types: asked(rule.Protocol()).and_then(|n| match is_icmp(n) {
                true => text(rule.IcmpTypesAndCodes()),
                false => Reading::Available(String::new()),
            }),
            asks_identity: asked(newest.clone().and_then(asks_identity)),
            names_accounts: asked(newest.and_then(|r| r.LocalUserAuthorizedList())).map(|list| !list.is_empty()),
        }
    }
}

fn read_in_apartment() -> Result<(Vec<WinProfile>, WinRules), PlatformError> {
    let _apartment = Apartment::enter()?;
    let unreachable = |e: windows::core::Error| PlatformError::Failed(format!("Windows Defender Firewall could not be reached: {e}"));
    // SAFETY: COM is initialised on this thread; every interface below lives and dies on it.
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER).map_err(unreachable)?;
        let current = asked(policy.CurrentProfileTypes());
        let profiles = vec![
            profile(&policy, NET_FW_PROFILE2_DOMAIN, FirewallProfile::Domain, &current),
            profile(&policy, NET_FW_PROFILE2_PRIVATE, FirewallProfile::Private, &current),
            profile(&policy, NET_FW_PROFILE2_PUBLIC, FirewallProfile::Public, &current),
        ];
        let rules = policy.Rules().map_err(unreachable)?;
        // The first thing that went wrong while listing; the rules that were read are still shown.
        let mut incomplete = None;
        let total = match rules.Count() {
            Ok(n) => Reading::from_result(u32::try_from(n).map_err(|e| format!("Windows gave a count that is none: {e}"))),
            Err(e) => Reading::unavailable(format!("Windows would not say how many there are: {e}")),
        };
        let mut out = Vec::new();
        let en: IEnumVARIANT = rules._NewEnum().and_then(|u| u.cast()).map_err(unreachable)?;
        while out.len() < MAX_FIREWALL_RULES {
            let mut item = [VARIANT::default()];
            let mut got = 0u32;
            if let Err(e) = en.Next(&mut item, &mut got).ok() {
                incomplete = incomplete.or(Some(format!("Windows stopped listing them: {e}")));
                break;
            }
            if got == 0 {
                break;
            }
            match IDispatch::try_from(&item[0]).and_then(|d| d.cast::<INetFwRule>()) {
                Ok(rule) => out.push(raw_rule(&rule)),
                Err(e) => incomplete = incomplete.or(Some(format!("Windows would not give one of them: {e}"))),
            }
        }
        Ok((
            profiles,
            WinRules {
                rules: out,
                total,
                incomplete,
            },
        ))
    }
}

/// The real firewall through COM.
pub struct ComFirewall;

impl WinFirewallPort for ComFirewall {
    fn read(&self) -> Result<(Vec<WinProfile>, WinRules), PlatformError> {
        std::thread::Builder::new()
            .name("firewall-com".into())
            .spawn(read_in_apartment)
            .map_err(|e| PlatformError::Failed(format!("The firewall thread could not start: {e}")))?
            .join()
            .map_err(|_| PlatformError::Failed("The firewall reader stopped unexpectedly.".into()))?
    }
}
