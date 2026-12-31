//! The network interfaces and the Wi-Fi network joined (WP-35), for the timeline's network change events. Interfaces come
//! from sysinfo (one cheap call); the Wi-Fi adapter and network name from a small tool per OS, run at most once a minute
//! with a timeout. Observe-only.

use crate::parse::wifi;
use dyno_core::netchange::{classify, usable, Link, NetState};
use dyno_core::ports::{NetworkLinks, PlatformError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a Wi-Fi tool's answer is reused.
const WIFI_TTL: Duration = Duration::from_secs(60);
/// Longest a Wi-Fi tool may run.
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);

/// What the OS says about Wi-Fi: its adapters and the network joined.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiInfo {
    /// Interface names the OS lists as Wi-Fi adapters.
    pub devices: Vec<String>,
    /// The network joined, when the OS tells.
    pub ssid: Option<String>,
}

/// Reads [`WifiInfo`]; a seam so the interface logic is tested without any tool.
pub trait WifiProbe: Send + Sync {
    /// One read. A computer without Wi-Fi, or without a tool that names the network, gives an empty answer.
    ///
    /// # Errors
    /// The tool that usually answers did not this time.
    fn read(&self) -> Result<WifiInfo, String>;
}

/// The real tools: `networksetup` (macOS), `iwgetid` then `nmcli` and `/sys/class/net/*/wireless` (Linux), `netsh wlan` (Windows).
#[derive(Debug, Default)]
pub struct OsWifi;

fn run(program: &str, args: &[&str]) -> Result<String, PlatformError> {
    let mut cmd = crate::process::command(program);
    cmd.args(args);
    crate::process::output_text(cmd, TOOL_TIMEOUT)
}

/// What the tool said, or `None` when it has nothing to say: it isn't there, or it ends with an error, as these do without a network
/// or without Wi-Fi.
///
/// # Errors
/// It did not end in time, so nobody knows.
fn said(asked: Result<String, PlatformError>) -> Result<Option<String>, String> {
    match asked {
        Ok(text) => Ok(Some(text)),
        Err(PlatformError::Timeout(why)) => Err(why),
        Err(why) => {
            log::debug!("A Wi-Fi tool names no network: {why}");
            Ok(None)
        }
    }
}

impl WifiProbe for OsWifi {
    fn read(&self) -> Result<WifiInfo, String> {
        if cfg!(target_os = "macos") {
            // Every Mac has ports, so this one always answers.
            let ports = run("/usr/sbin/networksetup", &["-listallhardwareports"]).map_err(|e| e.to_string())?;
            let devices = wifi::mac_wifi_devices(&ports)?;
            let ssid = match devices.first() {
                Some(d) => said(run("/usr/sbin/networksetup", &["-getairportnetwork", d]))?.and_then(|t| wifi::mac_ssid(&t)),
                None => None,
            };
            Ok(WifiInfo { devices, ssid })
        } else if cfg!(windows) {
            let shown = said(run("netsh", &["wlan", "show", "interfaces"]))?;
            Ok(match shown.and_then(|t| wifi::netsh_wifi(&t)) {
                Some((name, ssid)) => WifiInfo { devices: vec![name], ssid },
                None => WifiInfo::default(),
            })
        } else {
            let devices = linux_wireless_devices(std::path::Path::new("/sys/class/net"))?;
            if devices.is_empty() {
                return Ok(WifiInfo::default());
            }
            let ssid = linux_ssid(run)?;
            Ok(WifiInfo { devices, ssid })
        }
    }
}

fn linux_ssid(ask: impl Fn(&str, &[&str]) -> Result<String, PlatformError>) -> Result<Option<String>, String> {
    let ssid = said(ask("iwgetid", &["-r"]))?.and_then(|t| wifi::iwgetid_ssid(&t));
    if ssid.is_some() {
        return Ok(ssid);
    }
    // Without "no" it may search for networks first, for up to 15 seconds.
    let list = ["-t", "-f", "active,ssid", "dev", "wifi", "list", "--rescan", "yes"];
    Ok(said(ask("nmcli", &list))?.and_then(|t| wifi::nmcli_ssid(&t)))
}

/// Interfaces under `root` (`/sys/class/net`) that have a `wireless` folder.
///
/// # Errors
/// The folder can't be listed.
pub fn linux_wireless_devices(root: &std::path::Path) -> Result<Vec<String>, String> {
    let rd = std::fs::read_dir(root).map_err(|e| format!("{} could not be read: {e}.", root.display()))?;
    let mut v: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().join("wireless").is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    Ok(v)
}

/// Where the interface addresses come from; a seam for tests.
pub trait Interfaces: Send + Sync {
    /// Every interface with all its addresses.
    ///
    /// # Errors
    /// The system does not give its list.
    fn all(&self) -> Result<Vec<(String, Vec<std::net::IpAddr>)>, String>;
}

/// sysinfo's interface list.
#[derive(Debug, Default)]
pub struct SysinfoInterfaces;

impl Interfaces for SysinfoInterfaces {
    fn all(&self) -> Result<Vec<(String, Vec<std::net::IpAddr>)>, String> {
        let nets = sysinfo::Networks::new_with_refreshed_list()
            .map_err(|why| format!("The system does not give its list of network interfaces: {why}."))?;
        Ok(nets
            .iter()
            .map(|(name, data)| {
                (
                    name.to_string_lossy().into_owned(),
                    data.ip_networks().iter().map(|n| n.addr).collect(),
                )
            })
            .collect())
    }
}

/// The links of this machine.
pub struct OsLinks {
    interfaces: Box<dyn Interfaces>,
    wifi: Box<dyn WifiProbe>,
    cache: Mutex<Option<(Instant, WifiInfo)>>,
}

impl OsLinks {
    /// The real interfaces and tools.
    pub fn new() -> OsLinks {
        OsLinks::with(Box::new(SysinfoInterfaces), Box::new(OsWifi))
    }

    /// Links over the given sources (tests).
    pub fn with(interfaces: Box<dyn Interfaces>, wifi: Box<dyn WifiProbe>) -> OsLinks {
        OsLinks {
            interfaces,
            wifi,
            cache: Mutex::new(None),
        }
    }

    fn wifi_info(&self) -> Result<WifiInfo, String> {
        let mut c = self.cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, info)) = c.as_ref() {
            if at.elapsed() < WIFI_TTL {
                return Ok(info.clone());
            }
        }
        let info = self.wifi.read()?;
        *c = Some((Instant::now(), info.clone()));
        Ok(info)
    }
}

impl Default for OsLinks {
    fn default() -> Self {
        OsLinks::new()
    }
}

impl NetworkLinks for OsLinks {
    fn links(&self) -> Result<NetState, PlatformError> {
        // A part that is missing for a moment would look like a network that went and came back.
        let wifi = self.wifi_info().map_err(PlatformError::Failed)?;
        let mut links: Vec<Link> = self
            .interfaces
            .all()
            .map_err(PlatformError::Failed)?
            .into_iter()
            .map(|(name, addrs)| {
                let is_wifi = wifi.devices.iter().any(|d| d == &name);
                let mut addresses: Vec<std::net::IpAddr> = addrs.into_iter().filter(usable).collect();
                addresses.sort();
                addresses.dedup();
                Link {
                    kind: classify(&name, is_wifi),
                    name,
                    addresses,
                }
            })
            .collect();
        links.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(NetState { links, ssid: wifi.ssid })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::netchange::LinkKind;
    use std::sync::Arc;

    struct Fixed(Vec<(String, Vec<std::net::IpAddr>)>);
    impl Interfaces for Fixed {
        fn all(&self) -> Result<Vec<(String, Vec<std::net::IpAddr>)>, String> {
            Ok(self.0.clone())
        }
    }

    struct Counting(Arc<Mutex<u32>>, WifiInfo);
    impl WifiProbe for Counting {
        fn read(&self) -> Result<WifiInfo, String> {
            *self.0.lock().unwrap() += 1;
            Ok(self.1.clone())
        }
    }

    /// Answers from the front, and fails when nothing is left.
    struct Then(Mutex<Vec<WifiInfo>>);
    impl WifiProbe for Then {
        fn read(&self) -> Result<WifiInfo, String> {
            self.0.lock().unwrap().pop().ok_or_else(|| "too slow".into())
        }
    }

    struct Gone;
    impl Interfaces for Gone {
        fn all(&self) -> Result<Vec<(String, Vec<std::net::IpAddr>)>, String> {
            Err("no list".into())
        }
    }

    /// Asking for the name starts no search for networks (roadmap 1168).
    #[test]
    fn linux_is_asked_for_the_name_of_the_network_without_a_search() {
        let ask = |of_iwgetid: Result<String, PlatformError>| {
            let calls = std::cell::RefCell::new(Vec::new());
            let of_iwgetid = std::cell::RefCell::new(Some(of_iwgetid));
            let ssid = linux_ssid(|program, args| {
                calls.borrow_mut().push(format!("{program} {}", args.join(" ")));
                match program {
                    "iwgetid" => of_iwgetid.take().unwrap(),
                    _ => Ok("no:Other\nyes:Home\n".into()),
                }
            });
            (ssid, calls.into_inner())
        };
        let nmcli = "nmcli -t -f active,ssid dev wifi list --rescan no";
        let not_there = Err(PlatformError::Unsupported("iwgetid is not there".into()));
        assert_eq!(ask(not_there), (Ok(Some("Home".into())), vec!["iwgetid -r".into(), nmcli.into()]));
        assert_eq!(ask(Ok("Cafe\n".into())), (Ok(Some("Cafe".into())), vec!["iwgetid -r".into()]));
        let late = Err(PlatformError::Timeout("iwgetid took too long".into()));
        assert_eq!(
            ask(late),
            (Err("iwgetid took too long".into()), vec!["iwgetid -r".into()]),
            "nobody knows"
        );
    }

    /// With an empty answer instead the timeline would tell of a network that was left (R20).
    #[test]
    fn a_look_that_failed_is_no_look() {
        let links = OsLinks::with(Box::new(Fixed(vec![])), Box::new(Then(Mutex::new(vec![WifiInfo::default()]))));
        assert!(links.links().is_ok());
        let failing = OsLinks::with(Box::new(Fixed(vec![])), Box::new(Then(Mutex::default())));
        assert!(failing.links().unwrap_err().to_string().contains("too slow"));
        let gone = OsLinks::with(Box::new(Gone), Box::new(Then(Mutex::new(vec![WifiInfo::default()]))));
        assert!(gone.links().unwrap_err().to_string().contains("no list"));
    }

    #[test]
    fn only_a_tool_that_did_not_end_is_a_failure() {
        assert_eq!(said(Ok("x".into())), Ok(Some("x".into())));
        assert_eq!(said(Err(PlatformError::Failed("exit 255".into()))), Ok(None), "no network");
        assert_eq!(said(Err(PlatformError::Unsupported("not here".into()))), Ok(None));
        assert!(said(Err(PlatformError::Timeout("too slow".into()))).is_err());
    }

    fn ip(s: &str) -> std::net::IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn interfaces_are_classified_filtered_and_sorted() {
        let calls = Arc::new(Mutex::new(0));
        let links = OsLinks::with(
            Box::new(Fixed(vec![
                ("utun4".into(), vec![ip("10.8.0.2"), ip("fe80::1")]),
                ("en0".into(), vec![ip("192.168.1.5"), ip("fe80::2"), ip("192.168.1.5")]),
                ("lo0".into(), vec![ip("127.0.0.1")]),
            ])),
            Box::new(Counting(
                calls.clone(),
                WifiInfo {
                    devices: vec!["en0".into()],
                    ssid: Some("Home".into()),
                },
            )),
        );
        let s = links.links().unwrap();
        assert_eq!(s.ssid.as_deref(), Some("Home"));
        let by = |n: &str| s.links.iter().find(|l| l.name == n).unwrap().clone();
        assert_eq!(by("en0").kind, LinkKind::Wifi);
        assert_eq!(by("en0").addresses, vec![ip("192.168.1.5")]);
        assert_eq!(by("utun4").kind, LinkKind::Vpn);
        assert_eq!(by("utun4").addresses, vec![ip("10.8.0.2")]);
        assert_eq!(by("lo0").kind, LinkKind::Ignored);
        assert!(by("lo0").addresses.is_empty());
        assert_eq!(s.links.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["en0", "lo0", "utun4"]);
        // The tool is not run again within its time to live.
        links.links().unwrap();
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn wireless_devices_are_found_by_their_folder() {
        let t = paddock_testkit::private_tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("wlan0/wireless")).unwrap();
        std::fs::create_dir_all(t.path().join("eth0/device")).unwrap();
        assert_eq!(linux_wireless_devices(t.path()), Ok(vec!["wlan0".into()]));
        assert!(linux_wireless_devices(&t.path().join("missing")).is_err());
    }

    #[test]
    fn the_real_interfaces_can_be_read() {
        // Only that it does not fail or panic: what is there depends on the machine.
        assert!(SysinfoInterfaces.all().unwrap().iter().all(|(n, _)| !n.is_empty()));
    }
}
