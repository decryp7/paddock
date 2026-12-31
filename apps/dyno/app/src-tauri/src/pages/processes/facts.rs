//! What the details of one process say, in words.

use crate::pages::parts::Tone;
use crate::pages::words;
use dyno_core::metrics::Reading;
use dyno_core::network::{ConnectionRow, Exposure, ListenerRow, NetworkSnapshot, Owner, Proto};
use dyno_core::process::{priority_name, ListOrReason, Measured, ParentLink, Pid, ProcessDetails, ProcessSample, SignatureInfo};
use dyno_core::time::Timestamp;
use gpui::number::Region;

const NOT_READ: &str = "Not available";

/// The system was asked, and nothing starts it.
const NO_STARTUP: &str = "No startup entry found";

/// A word with a colour of its own.
#[derive(Debug, PartialEq)]
pub(super) struct Mark {
    pub words: String,
    pub tone: Tone,
}

pub(super) fn signed(by: &SignatureInfo) -> Mark {
    let mark = |words: &str, tone| Mark {
        words: words.to_owned(),
        tone,
    };
    match by {
        SignatureInfo::Signed(name) => mark(name, Tone::Good),
        SignatureInfo::Unsigned => mark("Not signed", Tone::Warning),
        SignatureInfo::Invalid(why) => mark(&format!("Invalid signature: {why}"), Tone::Danger),
        SignatureInfo::Unknown(why) => mark(why, Tone::Info),
    }
}

/// The cores that a process may use: "all 8 cores", "0–3, 6".
pub(super) fn cores(mask: u64, count: usize) -> String {
    let count = count.min(64);
    let on: Vec<_> = (0..count).filter(|core| mask >> core & 1 == 1).collect();
    if on.is_empty() {
        return "none".into();
    }
    if on.len() == count {
        return format!("all {count} cores");
    }
    let runs = on.chunk_by(|a, b| a + 1 == *b).map(|run| match run {
        [one] => one.to_string(),
        [one, two] => format!("{one}, {two}"),
        [first, .., last] => format!("{first}–{last}"),
        [] => String::new(),
    });
    runs.collect::<Vec<_>>().join(", ")
}

fn measured<T: Copy>(value: &Measured<T>, write: impl Fn(T) -> String) -> String {
    match value {
        Measured::Value(v) => write(*v),
        Measured::Unavailable { reason } => format!("Not known: {}", words::why(*reason)),
    }
}

/// Below the name: "PID 412, tester".
pub(super) fn whose(p: &ProcessSample) -> String {
    match &p.user {
        Measured::Value(user) => format!("PID {}, {user}", p.pid),
        Measured::Unavailable { .. } => format!("PID {}, account not known", p.pid),
    }
}

/// The lines between the signature and the end. `live` is the process in the newest reading.
pub(super) fn facts(
    d: &ProcessDetails,
    live: Option<&ProcessSample>,
    count: usize,
    now: Timestamp,
    region: &Region,
) -> Vec<(&'static str, String)> {
    let number = |n: &Reading<u32>| known(n, |n| region.number((*n).into(), 0));
    let handles = if cfg!(windows) { "Handles" } else { "File descriptors" };
    let live = live.map(|p| {
        let cpu = measured(&p.cpu, |v| words::percent(v.into(), region));
        let memory = measured(&p.memory, |v| words::memory(v, region));
        format!("CPU {cpu}\nMemory {memory}")
    });
    vec![
        ("Started", measured(&d.process.started, |at| words::ago(at, now))),
        ("Priority", known(&d.priority, |p| priority_name(*p).into())),
        ("Cores", known(&d.affinity, |mask| cores(*mask, count))),
        (
            "Efficiency mode",
            known(&d.efficiency_mode, |on| if *on { "On" } else { "Off" }.into()),
        ),
        ("Threads", number(&d.threads)),
        (handles, number(&d.handles)),
        (
            "Starts with",
            known(&d.startup_source, |by| by.clone().unwrap_or_else(|| NO_STARTUP.into())),
        ),
        ("In use", live.unwrap_or_else(|| NOT_READ.into())),
    ]
}

/// The value, or why it is not known: there is room for the sentence.
fn known<T>(value: &Reading<T>, write: impl Fn(&T) -> String) -> String {
    match value {
        Reading::Available(value) => write(value),
        Reading::Unavailable(why) => why.clone(),
    }
}

/// The command line in one, or what to say in its place.
pub(super) fn command(d: &ProcessDetails) -> Result<String, String> {
    match &d.command_line {
        ListOrReason::Items { items, .. } if items.is_empty() => Err("It has none.".into()),
        ListOrReason::Items { items, truncated } => {
            let cut = if *truncated { " …" } else { "" };
            Ok(items.join(" ") + cut)
        }
        ListOrReason::Unavailable(why) => Err(why.clone()),
    }
}

/// The folder that it runs in.
pub(super) fn folder(d: &ProcessDetails) -> String {
    known(&d.cwd, String::clone)
}

/// The processes that started this one, the nearest first, and what is to be said of the first of all.
pub(super) fn parents(d: &ProcessDetails) -> (&[ParentLink], Option<String>) {
    match &d.parents {
        ListOrReason::Items { items, truncated: true } => {
            let last = items.last().map_or(&d.process.name, |link| &link.name);
            (items, Some(format!("What started {last} is not known. It may have ended.")))
        }
        ListOrReason::Items { items, .. } if items.is_empty() => (items, Some("The system itself started this process.".into())),
        ListOrReason::Items { items, .. } => (items, None),
        ListOrReason::Unavailable(why) => (&[], Some(why.clone())),
    }
}

/// The part of the network that belongs to one process.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Network {
    /// Received and sent each second.
    pub traffic: Option<(f64, f64)>,
    /// What could not be read.
    pub notes: Vec<String>,
    pub listens: Vec<String>,
    pub connected: Vec<String>,
}

/// What one process receives and sends each second.
pub(super) fn traffic((received, sent): (f64, f64), region: &Region) -> String {
    format!("↓ {}   ↑ {}", words::rate(received, region), words::rate(sent, region))
}

fn proto(p: Proto) -> &'static str {
    match p {
        Proto::Tcp => "TCP",
        Proto::Udp => "UDP",
    }
}

fn listens(l: &ListenerRow) -> String {
    let who = match l.exposure {
        Exposure::AllInterfaces => "exposed",
        Exposure::Loopback => "this computer only",
        Exposure::Interface => "one interface",
    };
    format!("{} {}:{}, {who}", proto(l.proto), l.local, l.port)
}

fn connected(c: &ConnectionRow) -> String {
    format!("{} {}:{}, {}", proto(c.proto), c.remote, c.remote_port, c.state_label)
}

pub(super) fn network(all: &NetworkSnapshot, pid: Pid) -> Network {
    let own = |owner: &Owner| matches!(owner, Owner::Process { pid: p, .. } if *p == pid);
    let mut notes = Vec::new();
    let rows = match &all.traffic {
        Reading::Available(read) => match &read.value().rows {
            Reading::Available(rows) => rows.as_slice(),
            Reading::Unavailable(why) => {
                notes.push(why.clone());
                &[]
            }
        },
        Reading::Unavailable(why) => {
            notes.push(why.clone());
            &[]
        }
    };
    let traffic = rows.iter().find(|t| t.pid == pid).map(|t| (t.rx_bps, t.tx_bps));
    notes.extend(all.note.clone());
    match all.truncated {
        0 => {}
        1 => notes.push("1 more connection of this computer was left out of the list.".into()),
        n => notes.push(format!("{n} more connections of this computer were left out of the list.")),
    }
    // One of them may belong to this process.
    match all.unknown_owners {
        0 => {}
        1 => notes.push("Dyno could not find out which program 1 connection belongs to.".into()),
        n => notes.push(format!("Dyno could not find out which programs {n} connections belong to.")),
    }
    Network {
        traffic,
        notes,
        listens: all.listeners.iter().filter(|l| own(&l.owner)).map(listens).collect(),
        connected: all.connections.iter().filter(|c| own(&c.owner)).map(connected).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::network_traffic::{Traffic, TrafficRow};
    use dyno_core::process::UnavailableReason;
    use dyno_core::read_at::ReadAt;
    use dyno_core::read_via::ReadVia;
    use dyno_platform::fake::{details_of, process};

    fn british() -> Region {
        Region::new("en-GB").unwrap()
    }

    #[test]
    fn cores_are_written_in_runs() {
        for (mask, count, wanted) in [
            (0b1111, 8, "0–3"),
            (0b1011, 8, "0, 1, 3"),
            (0b1111_0111, 9, "0–2, 4–7"),
            (0xff, 8, "all 8 cores"),
            (0, 8, "none"),
            (0xff00, 8, "none"),
            (u64::MAX, 64, "all 64 cores"),
            (1, 200, "0"),
        ] {
            assert_eq!(cores(mask, count), wanted, "{mask:b} of {count}");
        }
    }

    #[test]
    fn a_signature_says_who_or_why_not() {
        let of = |s| {
            let mark = signed(&s);
            (mark.words, mark.tone)
        };
        assert_eq!(of(SignatureInfo::Signed("Example".into())), ("Example".into(), Tone::Good));
        assert_eq!(of(SignatureInfo::Unsigned), ("Not signed".into(), Tone::Warning));
        assert_eq!(
            of(SignatureInfo::Invalid("changed".into())),
            ("Invalid signature: changed".into(), Tone::Danger)
        );
        assert_eq!(
            of(SignatureInfo::Unknown("Not checked.".into())),
            ("Not checked.".into(), Tone::Info)
        );
    }

    #[test]
    fn what_was_not_read_says_why() {
        let mut d = details_of(process(10, "editor", 3.0));
        let why = |what: &str| format!("{what} was refused.");
        d.priority = Reading::Unavailable(why("priority"));
        d.affinity = Reading::Unavailable(why("affinity"));
        d.efficiency_mode = Reading::Unavailable(why("mode"));
        d.threads = Reading::Unavailable(why("threads"));
        d.handles = Reading::Unavailable(why("handles"));
        d.startup_source = Reading::Unavailable(why("startup"));
        d.cwd = Reading::Unavailable(why("folder"));
        d.command_line = ListOrReason::Unavailable(why("command"));
        d.process.started = Measured::unavailable(UnavailableReason::NeedsAdmin);
        let handles = if cfg!(windows) { "Handles" } else { "File descriptors" };
        let says = |d: &ProcessDetails, name: &str| {
            facts(d, None, 8, Timestamp(1), &british())
                .into_iter()
                .find(|f| f.0 == name)
                .unwrap()
                .1
        };
        for (name, wanted) in [
            ("Started", "Not known: Needs administrator rights to read"),
            ("Priority", "priority was refused."),
            ("Cores", "affinity was refused."),
            ("Efficiency mode", "mode was refused."),
            ("Threads", "threads was refused."),
            (handles, "handles was refused."),
            ("Starts with", "startup was refused."),
            ("In use", NOT_READ),
        ] {
            assert_eq!(says(&d, name), wanted, "{name}");
        }
        assert_eq!((command(&d), folder(&d)), (Err(why("command")), why("folder")));
        // There is none, which is something else.
        d.startup_source = Reading::Available(None);
        d.command_line = ListOrReason::capped(Vec::new());
        assert_eq!(says(&d, "Starts with"), NO_STARTUP);
        assert_eq!(command(&d), Err("It has none.".into()));
    }

    #[test]
    fn the_first_of_the_parents_says_whether_it_is_the_first() {
        let mut d = details_of(process(10, "editor", 3.0));
        let mut says = |parents| {
            d.parents = parents;
            let (links, more) = super::parents(&d);
            (links.len(), more)
        };
        let link = |name: &str| ParentLink { pid: 7, name: name.into() };
        let items = |items, truncated| ListOrReason::Items { items, truncated };
        assert_eq!(says(items(vec![link("shell"), link("login")], false)), (2, None));
        assert_eq!(
            says(items(vec![link("shell")], true)),
            (1, Some("What started shell is not known. It may have ended.".into()))
        );
        assert_eq!(
            says(items(vec![], false)),
            (0, Some("The system itself started this process.".into()))
        );
        assert_eq!(says(ListOrReason::Unavailable("Not read.".into())), (0, Some("Not read.".into())));
    }

    /// The details are read once. The line "In use" is of the newest reading, or it says that there is none.
    #[test]
    fn now_is_the_newest_reading() {
        let d = details_of(process(10, "editor", 3.0));
        let mut live = process(10, "editor", 40.0);
        live.memory = Measured::unavailable(UnavailableReason::NotPermitted);
        let facts = facts(&d, Some(&live), 8, Timestamp(70_000), &british());
        let of = |name| facts.iter().find(|f| f.0 == name).unwrap().1.replace('\u{a0}', " ");
        assert_eq!(
            of("In use"),
            "CPU 40 %\nMemory Not known: The system does not let Dyno read this process"
        );
        assert_eq!(of("Started"), "1 minute ago");
    }

    #[test]
    fn the_traffic_is_of_this_process_with_what_it_receives_first() {
        let row = |pid, rx_bps, tx_bps| TrafficRow {
            pid,
            name: "x".into(),
            rx_bps,
            tx_bps,
        };
        let all = |rows| NetworkSnapshot {
            traffic: Reading::Available(ReadAt::new(
                Traffic {
                    rows,
                    via: ReadVia::default(),
                    others: None,
                },
                Timestamp(1),
            )),
            ..Default::default()
        };
        let known = all(Reading::Available(vec![row(1, 9.0, 9.0), row(2, 3_072.0, 5.0)]));
        let two = network(&known, 2);
        assert_eq!((two.traffic, &two.notes[..]), (Some((3_072.0, 5.0)), &[][..]));
        let words = traffic((3_072.0, 5.0), &british()).replace('\u{a0}', " ");
        assert_eq!(words, "↓ 3 KB/s   ↑ 5 B/s");
        let unread = network(&all(Reading::unavailable("Not read.")), 2);
        assert_eq!((unread.traffic, unread.notes), (None, vec!["Not read.".to_string()]));
    }

    #[test]
    fn the_network_of_a_process_leaves_out_the_others() {
        let owner = |pid| Owner::Process {
            pid,
            name: "x".into(),
            path: None,
        };
        let listens = |pid, exposure| ListenerRow {
            proto: Proto::Tcp,
            ipv6: false,
            local: "0.0.0.0".into(),
            port: 80,
            exposure,
            owner: owner(pid),
            first_seen: None,
        };
        let all = NetworkSnapshot {
            listeners: vec![listens(1, Exposure::AllInterfaces), listens(2, Exposure::Loopback)],
            traffic: Reading::unavailable("Not on this system."),
            unknown_owners: 2,
            truncated: 3,
            ..Default::default()
        };
        let one = network(&all, 1);
        assert_eq!(one.listens, ["TCP 0.0.0.0:80, exposed"]);
        assert!(one.connected.is_empty() && one.traffic.is_none());
        assert_eq!(
            one.notes,
            [
                "Not on this system.",
                "3 more connections of this computer were left out of the list.",
                "Dyno could not find out which programs 2 connections belong to."
            ]
        );
    }
}
