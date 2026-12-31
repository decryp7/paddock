//! The neighbour tables (ARP for IPv4, NDP for IPv6): who the OS has talked to on the local network, with their hardware
//! addresses. Dyno reads them to let the user pick a computer to add, and to see a woken computer answer. The parsers here
//! take the text of `arp -an`, `ndp -an`, `/proc/net/arp` and `ip neigh`; they never panic, cap what they read, and skip lines
//! they do not understand. Windows reads the table through the OS API and builds [`Neighbour`] directly.

use super::mac::Mac;
use crate::metrics::{not_understood, Reading};
use serde::{Deserialize, Serialize};

/// The most entries a read keeps.
pub const MAX_NEIGHBOURS: usize = 4096;
/// The most text a parser looks at (bytes).
pub const MAX_TABLE_TEXT: usize = 1 << 20;
/// The longest line a parser looks at; a longer one is skipped.
pub const MAX_LINE: usize = 512;

/// How fresh an entry is, in the words of the kernel's neighbour state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NeighbourState {
    /// Confirmed reachable recently.
    Reachable,
    /// Known but not confirmed lately.
    Stale,
    /// Being probed now (including the delay before a probe).
    Probe,
    /// Added by hand or by the OS; never ages.
    Permanent,
    /// The OS cannot tell the freshness (an old table format).
    Unknown,
}

/// What stands for the name before anybody asked for it.
pub const NAME_NOT_ASKED: &str = "Dyno has not asked for its name.";

/// One neighbour table entry that has a hardware address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Neighbour {
    /// The hardware address.
    pub mac: Mac,
    /// The IP address, as text.
    pub ip: String,
    /// The interface name the entry belongs to.
    pub interface: String,
    /// How fresh it is.
    pub state: NeighbourState,
    /// Its host name. `None`: the name server knows none. Only "Add from network" asks.
    pub name: Reading<Option<String>>,
}

/// The neighbour tables as one look found them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Neighbours {
    /// The entries.
    pub entries: Vec<Neighbour>,
    /// The system keeps two tables, for IPv4 and for IPv6, and one could not be read: which one, and why. `entries` is then not all of it.
    pub left_out: Option<String>,
}

impl From<Vec<Neighbour>> for Neighbours {
    fn from(entries: Vec<Neighbour>) -> Neighbours {
        Neighbours { entries, left_out: None }
    }
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    // Cut on a char boundary at the cap, so a huge input is bounded without panicking.
    let mut end = text.len().min(MAX_TABLE_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].lines().filter(|l| l.len() <= MAX_LINE)
}

/// What a line of a table is.
enum Row {
    /// An entry.
    Is(Neighbour),
    /// One without an address to use: incomplete, failed or no hardware address of six bytes.
    WithoutAddress,
    /// Nothing that this table has.
    Odd,
}

/// The entries of a table. One odd line among good ones is left out.
///
/// # Errors
/// It says something, and every line is odd.
fn table<'a>(text: &'a str, tool: &str, row: impl Fn(&[&'a str]) -> Row) -> Result<Vec<Neighbour>, String> {
    let (mut out, mut is_known) = (Vec::new(), text.trim().is_empty());
    for line in lines(text) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let row = row(&words);
        is_known |= !matches!(row, Row::Odd);
        if let (Row::Is(n), true) = (row, out.len() < MAX_NEIGHBOURS) {
            out.push(n);
        }
    }
    is_known.then_some(out).ok_or_else(|| not_understood(tool))
}

fn entry(ip: String, mac: Result<Mac, impl Sized>, interface: &str, state: NeighbourState) -> Row {
    let Ok(mac) = mac else { return Row::WithoutAddress };
    Row::Is(Neighbour {
        name: Reading::unavailable(NAME_NOT_ASKED),
        mac,
        ip,
        interface: interface.to_string(),
        state,
    })
}

fn clean_ip(token: &str) -> Option<String> {
    let t = token.trim_matches(|c| c == '(' || c == ')');
    // Link-local IPv6 may carry a `%zone`; the zone is the interface, kept separately.
    let bare = t.split('%').next().unwrap_or("");
    bare.parse::<std::net::IpAddr>().ok().map(|ip| ip.to_string())
}

/// The word after `name`.
fn after<'a>(words: &[&'a str], name: &str) -> Option<&'a str> {
    words.get(words.iter().position(|w| *w == name)? + 1).copied()
}

/// Parses BSD/macOS `arp -an`: `? (192.0.2.7) at 2:0:5e:10:0:1 on en0 ifscope [ethernet]`; `(incomplete)` lines are skipped.
/// The state is [`NeighbourState::Unknown`] (`arp` does not say) except `permanent`. An empty table prints nothing.
///
/// # Errors
/// It is something else.
pub fn parse_arp_an(text: &str) -> Result<Vec<Neighbour>, String> {
    table(text, "arp", |words| {
        let [_, ip, "at", mac, ..] = words else { return Row::Odd };
        let Some(ip) = ip.starts_with('(').then(|| clean_ip(ip)).flatten() else {
            return Row::Odd;
        };
        let state = if words.contains(&"permanent") {
            NeighbourState::Permanent
        } else {
            NeighbourState::Unknown
        };
        entry(ip, Mac::parse(mac), after(words, "on").unwrap_or_default(), state)
    })
}

/// Parses BSD/macOS `ndp -an`: `fe80::1%en0  2:0:5e:10:0:1  en0  23h59m  S  R` (columns: address, link-layer address, interface,
/// expire, state, flags). The state letters are R reachable, S stale, D delay, P probe, N none, I incomplete (skipped). An empty table
/// is the head alone.
///
/// # Errors
/// It is something else.
pub fn parse_ndp_an(text: &str) -> Result<Vec<Neighbour>, String> {
    table(text, "ndp", |words| {
        let [ip, mac, interface, rest @ ..] = words else { return Row::Odd };
        if *ip == "Neighbor" {
            return Row::WithoutAddress;
        }
        let Some(ip) = clean_ip(ip) else { return Row::Odd };
        let state = match rest.iter().find(|p| p.len() == 1 && "RSDPNI".contains(**p)) {
            Some(&"R") => NeighbourState::Reachable,
            Some(&"S") => NeighbourState::Stale,
            Some(&"D") | Some(&"P") => NeighbourState::Probe,
            Some(&"I") => return Row::WithoutAddress,
            _ => NeighbourState::Unknown,
        };
        entry(ip, Mac::parse(mac), interface, state)
    })
}

/// Parses Linux `/proc/net/arp`: header `IP address HW type Flags HW address Mask Device`, then rows. Flag bit 0x2 means complete
/// and 0x4 permanent; the file does not say fresh, so the state is [`NeighbourState::Unknown`]. An empty table is the header alone.
///
/// # Errors
/// It is something else.
pub fn parse_proc_net_arp(text: &str) -> Result<Vec<Neighbour>, String> {
    table(text, "/proc/net/arp", |words| {
        let [ip, _, flags, mac, _, interface, ..] = words else {
            return Row::Odd;
        };
        if *ip == "IP" {
            return Row::WithoutAddress;
        }
        let (Some(ip), Ok(flags)) = (clean_ip(ip), u32::from_str_radix(flags.trim_start_matches("0x"), 16)) else {
            return Row::Odd;
        };
        if flags & 0x2 == 0 {
            return Row::WithoutAddress;
        }
        let state = if flags & 0x4 != 0 {
            NeighbourState::Permanent
        } else {
            NeighbourState::Unknown
        };
        entry(ip, Mac::parse(mac), interface, state)
    })
}

/// Parses Linux `ip neigh show` (or `ip -o neigh`): `192.0.2.7 dev eth0 lladdr 02:00:5e:10:00:01 REACHABLE`. FAILED, INCOMPLETE
/// and NOARP entries have no usable address and are skipped. Behind the state there can be `proto NAME`. An empty table prints nothing.
///
/// # Errors
/// It is something else.
pub fn parse_ip_neigh(text: &str) -> Result<Vec<Neighbour>, String> {
    table(text, "ip", |words| {
        let (Some(ip), Some(interface)) = (words.first().and_then(|w| clean_ip(w)), after(words, "dev")) else {
            return Row::Odd;
        };
        let Some(mac) = after(words, "lladdr") else {
            return Row::WithoutAddress;
        };
        let state = words.iter().find_map(|w| match *w {
            "REACHABLE" => Some(NeighbourState::Reachable),
            "STALE" => Some(NeighbourState::Stale),
            "DELAY" | "PROBE" => Some(NeighbourState::Probe),
            "PERMANENT" => Some(NeighbourState::Permanent),
            _ => None,
        });
        entry(ip, Mac::parse(mac), interface, state.unwrap_or(NeighbourState::Unknown))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARP_AN: &str = "\
? (192.0.2.1) at 2:0:5e:10:0:1 on en0 ifscope [ethernet]
? (192.0.2.7) at (incomplete) on en0 ifscope [ethernet]
? (192.0.2.255) at ff:ff:ff:ff:ff:ff on en0 ifscope [ethernet]
? (224.0.0.251) at 1:0:5e:0:0:fb on en0 ifscope permanent [ethernet]
? (192.0.2.9) at 2:0:5e:10:0:9 on en1 permanent [ethernet]
garbage line
";

    #[test]
    fn arp_an_keeps_complete_unicast_entries() {
        let n = parse_arp_an(ARP_AN).unwrap();
        assert_eq!(n.len(), 2);
        assert_eq!(
            n[0],
            Neighbour {
                name: Reading::unavailable(NAME_NOT_ASKED),
                mac: Mac([2, 0, 0x5e, 0x10, 0, 1]),
                ip: "192.0.2.1".into(),
                interface: "en0".into(),
                state: NeighbourState::Unknown
            }
        );
        assert_eq!(n[1].state, NeighbourState::Permanent);
        assert_eq!(n[1].interface, "en1");
    }

    #[test]
    fn ndp_an_reads_states_and_drops_incomplete() {
        let text = "\
Neighbor                        Linklayer Address  Netif Expire    St Flgs Prbs
2001:db8::1                     2:0:5e:10:0:1      en0   23h59m50s S  R
fe80::1%en0                     2:0:5e:10:0:2      en0   permanent R
fe80::2%en0                     2:0:5e:10:0:3      en0   expired   S
fe80::3%en0                     (incomplete)       en0   expired   N
fe80::4%en0                     2:0:5e:10:0:4      en0   1s        D
fe80::5%en0                     2:0:5e:10:0:5      en0   1s        I
";
        let n = parse_ndp_an(text).unwrap();
        let states: Vec<_> = n.iter().map(|x| x.state).collect();
        assert_eq!(
            states,
            [
                NeighbourState::Stale,
                NeighbourState::Reachable,
                NeighbourState::Stale,
                NeighbourState::Probe
            ]
        );
        assert_eq!(n[1].ip, "fe80::1");
    }

    #[test]
    fn proc_net_arp_keeps_complete_rows() {
        let text = "\
IP address       HW type     Flags       HW address            Mask     Device
192.0.2.1        0x1         0x2         02:00:5e:10:00:01     *        eth0
192.0.2.2        0x1         0x0         00:00:00:00:00:00     *        eth0
192.0.2.3        0x1         0x6         02:00:5e:10:00:03     *        eth0
short row
";
        let n = parse_proc_net_arp(text).unwrap();
        assert_eq!(n.len(), 2);
        assert_eq!(n[0].interface, "eth0");
        assert_eq!(n[1].state, NeighbourState::Permanent);
    }

    #[test]
    fn ip_neigh_reads_states() {
        let text = "\
192.0.2.1 dev eth0 lladdr 02:00:5e:10:00:01 REACHABLE
192.0.2.2 dev eth0 lladdr 02:00:5e:10:00:02 STALE
192.0.2.3 dev eth0  FAILED
2001:db8::5 dev wlan0 lladdr 02:00:5e:10:00:05 router DELAY
192.0.2.4 dev eth0 lladdr 02:00:5e:10:00:04 PERMANENT
";
        let n = parse_ip_neigh(text).unwrap();
        let states: Vec<_> = n.iter().map(|x| x.state).collect();
        assert_eq!(
            states,
            [
                NeighbourState::Reachable,
                NeighbourState::Stale,
                NeighbourState::Probe,
                NeighbourState::Permanent
            ]
        );
        assert_eq!(n[2].interface, "wlan0");
    }

    /// "Nobody is there" is a form of its own for each tool, and never what is left of an answer that isn't understood (R13).
    #[test]
    fn an_empty_table_is_told_from_one_that_is_not_understood() {
        let ndp_head = "Neighbor  Linklayer Address  Netif Expire    St Flgs Prbs\n";
        let arp_head = "IP address       HW type     Flags       HW address            Mask     Device\n";
        for nobody in [
            parse_arp_an("? (192.0.2.1) at (incomplete) on en0 ifscope [ethernet]\n"),
            parse_ndp_an(ndp_head),
            parse_proc_net_arp(arp_head),
            parse_ip_neigh("192.0.2.3 dev eth0  FAILED\n"),
        ] {
            assert_eq!(nobody, Ok(vec![]));
        }
        for odd in [
            parse_arp_an("arp: something else happened\n"),
            parse_ndp_an("ndp: something else happened here\n"),
            parse_proc_net_arp("a table of quite another new kind\n"),
            parse_ip_neigh("Object \"neigh\" is unknown, try \"ip help\".\n"),
        ] {
            assert!(odd.unwrap_err().contains("does not understand"));
        }
        let told = "192.0.2.1 dev eth0 lladdr 02:00:5e:10:00:01 extern_learn REACHABLE proto zebra\n";
        assert_eq!(parse_ip_neigh(told).unwrap()[0].state, NeighbourState::Reachable);
    }

    #[test]
    fn parsers_survive_any_text_and_cap_what_they_keep() {
        for f in [parse_arp_an, parse_ndp_an, parse_proc_net_arp, parse_ip_neigh] {
            assert_eq!(f(""), Ok(vec![]));
            assert_eq!(f("\n  \t"), Ok(vec![]));
            assert!(f("\u{0}\u{ffff}é\n\n  \t").is_err());
            assert!(f(&"x".repeat(MAX_LINE + 10)).is_err());
            assert!(f(&"é".repeat(MAX_TABLE_TEXT)).is_err());
        }
        let many = "192.0.2.1 dev eth0 lladdr 02:00:5e:10:00:01 REACHABLE\n".repeat(MAX_NEIGHBOURS + 50);
        assert_eq!(parse_ip_neigh(&many).unwrap().len(), MAX_NEIGHBOURS);
    }

    proptest::proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,400}") {
            let _ = (parse_arp_an(&s), parse_ndp_an(&s), parse_proc_net_arp(&s), parse_ip_neigh(&s));
        }
    }
}
