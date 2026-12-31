//! The neighbour tables per OS: macOS `arp -an` and `ndp -an`; Linux `ip neigh` (both families, with freshness) and
//! `/proc/net/arp` when `ip` is missing; Windows the IP Helper table (`GetIpNetTable2`, in `win.rs`). Bounded and parsed by
//! `dyno_core::wol::neighbours`, which never panics.

use crate::runner::{tool, ToolRunner, TOOL_TIMEOUT};
use dyno_core::ports::PlatformError;
use dyno_core::wol::neighbours::{parse_arp_an, parse_ip_neigh, parse_ndp_an, parse_proc_net_arp, Neighbours, MAX_NEIGHBOURS};
use dyno_core::wol::wake::NeighbourSource;
use dyno_core::wol::NeighbourState;

#[cfg(windows)]
#[allow(unsafe_code)]
mod win;

/// Reads the tables the way this OS offers them.
pub struct OsNeighbours {
    runner: Box<dyn ToolRunner>,
    proc_net_arp: std::path::PathBuf,
}

impl OsNeighbours {
    /// Over `runner`, reading `/proc/net/arp` where Linux falls back to it.
    pub fn new(runner: Box<dyn ToolRunner>) -> OsNeighbours {
        OsNeighbours {
            runner,
            proc_net_arp: "/proc/net/arp".into(),
        }
    }

    #[cfg(test)]
    fn with_proc_file(mut self, path: std::path::PathBuf) -> OsNeighbours {
        self.proc_net_arp = path;
        self
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, PlatformError> {
        let out = self.runner.run_tool(&tool(program, args), TOOL_TIMEOUT)?;
        if out.ok {
            Ok(out.stdout)
        } else {
            Err(PlatformError::Failed(format!("{program} failed: {}", out.error)))
        }
    }

    /// BSD/macOS: ARP and NDP. When one of them can't be read, the answer names it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn bsd(&self) -> Result<Neighbours, PlatformError> {
        let v4 = self
            .run("/usr/sbin/arp", &["-an"])
            .and_then(|t| parse_arp_an(&t).map_err(PlatformError::Failed));
        let v6 = self
            .run("/usr/sbin/ndp", &["-an"])
            .and_then(|t| parse_ndp_an(&t).map_err(PlatformError::Failed));
        let without = |entries, kind, why: PlatformError| Neighbours {
            entries,
            left_out: Some(format!("Computers with an {kind} address are missing: {why}")),
        };
        match (v4, v6) {
            (Ok(mut all), Ok(v6)) => {
                all.extend(v6);
                Ok(all.into())
            }
            (Ok(v4), Err(why)) => Ok(without(v4, "IPv6", why)),
            (Err(why), Ok(v6)) => Ok(without(v6, "IPv4", why)),
            (Err(why), Err(_)) => Err(why),
        }
    }

    /// Linux: `ip neigh`, else `/proc/net/arp`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn linux(&self) -> Result<Neighbours, PlatformError> {
        let asked = self.run("ip", &["-o", "neigh", "show"]);
        match asked.and_then(|text| parse_ip_neigh(&text).map_err(PlatformError::Failed)) {
            Ok(all) => Ok(all.into()),
            Err(why) => {
                let text = std::fs::read_to_string(&self.proc_net_arp)
                    .map_err(|e| PlatformError::Unsupported(format!("the neighbour table is not readable ({why}; {e})")))?;
                Ok(Neighbours {
                    entries: parse_proc_net_arp(&text).map_err(PlatformError::Failed)?,
                    // The file has only the one kind.
                    left_out: Some(format!("Computers with an IPv6 address are missing: {why}")),
                })
            }
        }
    }
}

impl NeighbourSource for OsNeighbours {
    fn neighbours(&self) -> Result<Neighbours, PlatformError> {
        #[cfg(windows)]
        let mut all = Neighbours::from(win::table()?);
        #[cfg(target_os = "macos")]
        let mut all = self.bsd()?;
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut all = self.linux()?;
        // A multicast-looking IPv6 entry or a loopback is never a computer to wake.
        all.entries.retain(|n| {
            n.ip.parse::<std::net::IpAddr>()
                .is_ok_and(|ip| !ip.is_multicast() && !ip.is_loopback())
        });
        all.entries.truncate(MAX_NEIGHBOURS);
        Ok(all)
    }
}

/// The OS's neighbour state numbers (`NL_NEIGHBOR_STATE`) as a freshness; unreachable and incomplete entries have no address.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn state_of_nl(state: i32) -> Option<NeighbourState> {
    match state {
        2 | 3 => Some(NeighbourState::Probe),
        4 => Some(NeighbourState::Stale),
        5 => Some(NeighbourState::Reachable),
        6 => Some(NeighbourState::Permanent),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::script::{fail, out, Script};
    use super::*;

    fn over(answers: Vec<(&'static str, Result<crate::runner::ToolOutput, PlatformError>)>) -> OsNeighbours {
        OsNeighbours::new(Box::new(Script {
            answers,
            calls: Default::default(),
        }))
    }

    #[test]
    fn bsd_joins_arp_and_ndp_and_survives_one_failing() {
        let n = over(vec![
            ("arp", out("? (192.0.2.1) at 2:0:5e:10:0:1 on en0 ifscope [ethernet]\n")),
            (
                "ndp",
                out("Neighbor Linklayer Address Netif Expire St Flgs Prbs\n2001:db8::1 2:0:5e:10:0:1 en0 5s R\n"),
            ),
        ]);
        let both = n.bsd().unwrap();
        assert_eq!((both.entries.len(), both.left_out), (2, None));
        let n = over(vec![
            ("arp", out("? (192.0.2.1) at 2:0:5e:10:0:1 on en0 ifscope [ethernet]\n")),
            ("ndp", fail("no ipv6")),
        ]);
        let half = n.bsd().unwrap();
        assert_eq!(half.entries.len(), 1);
        assert!(half.left_out.is_some_and(|why| why.contains("IPv6") && why.contains("no ipv6")));
        let n = over(vec![
            ("arp", out("arp: something else\n")),
            ("ndp", out("Neighbor Linklayer Address Netif Expire St Flgs Prbs\n")),
        ]);
        let half = n.bsd().unwrap();
        assert!(half.entries.is_empty() && half.left_out.is_some_and(|why| why.contains("IPv4")));
        let n = over(vec![("arp", fail("denied")), ("ndp", fail("denied"))]);
        assert!(n.bsd().unwrap_err().to_string().contains("failed"));
    }

    #[test]
    fn linux_prefers_ip_and_falls_back_to_the_proc_file() {
        let n = over(vec![("ip", out("192.0.2.1 dev eth0 lladdr 02:00:5e:10:00:01 REACHABLE\n"))]);
        let all = n.linux().unwrap();
        assert_eq!((all.entries[0].state, all.left_out), (NeighbourState::Reachable, None));
        let dir = paddock_testkit::private_tempdir().unwrap();
        let f = dir.path().join("arp");
        std::fs::write(
            &f,
            "IP address HW type Flags HW address Mask Device\n192.0.2.2 0x1 0x2 02:00:5e:10:00:02 * eth0\n",
        )
        .unwrap();
        for ip in [vec![], vec![("ip", out("something else\n"))]] {
            let all = over(ip).with_proc_file(f.clone()).linux().unwrap();
            assert_eq!(all.entries.len(), 1);
            assert!(all.left_out.is_some_and(|why| why.contains("IPv6")), "the file has only IPv4");
        }
        let n = over(vec![]).with_proc_file(dir.path().join("missing"));
        assert!(n.linux().unwrap_err().to_string().contains("not readable"));
    }

    #[test]
    fn os_states_map_and_unusable_ones_have_none() {
        assert_eq!(state_of_nl(5), Some(NeighbourState::Reachable));
        assert_eq!(state_of_nl(4), Some(NeighbourState::Stale));
        assert_eq!(state_of_nl(2), Some(NeighbourState::Probe));
        assert_eq!(state_of_nl(6), Some(NeighbourState::Permanent));
        assert_eq!(state_of_nl(0), None);
        assert_eq!(state_of_nl(1), None);
        assert_eq!(state_of_nl(99), None);
    }
}
