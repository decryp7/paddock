//! What the details of one process say, in words.

use crate::pages::parts::Tone;
use crate::pages::words::{self, NOTHING};
use dyno_core::network::{ConnectionRow, Exposure, ListenerRow, NetworkSnapshot, Owner, Proto};
use dyno_core::process::{priority_name, Measured, Pid, ProcessDetails, ProcessSample, SignatureInfo};
use dyno_core::time::Timestamp;
use gpui::number::Region;

/// This system doesn't have it.
const NOT_HERE: &str = "Not available on this computer";
const NOT_READ: &str = "Not available";

/// Only the Linux agent looks for what starts a process.
const NO_STARTUP: &str = if cfg!(target_os = "linux") {
    "No startup entry found"
} else {
    NOT_HERE
};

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
        Measured::Unavailable { reason } => format!("Unavailable: {}", words::why(*reason)),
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
    let number = |n: Option<u32>| n.map_or(NOTHING.into(), |n| region.number(n.into(), 0));
    let handles = if cfg!(windows) { "Handles" } else { "File descriptors" };
    let or = |value: Option<String>, else_: &str| value.unwrap_or_else(|| else_.into());
    let live = live.map(|p| {
        let cpu = measured(&p.cpu, |v| words::percent(v.into(), region));
        let memory = measured(&p.memory, |v| words::memory(v, region));
        format!("CPU {cpu}\nMemory {memory}")
    });
    vec![
        ("Started", measured(&d.process.started, |at| words::ago(at, now))),
        ("Priority", or(d.priority.map(|p| priority_name(p).into()), NOT_HERE)),
        ("Cores", or(d.affinity.map(|mask| cores(mask, count)), NOT_HERE)),
        (
            "Efficiency mode",
            or(d.efficiency_mode.map(|on| if on { "On" } else { "Off" }.into()), NOT_HERE),
        ),
        ("Threads", number(d.threads)),
        (handles, number(d.handles)),
        ("Starts with", or(d.startup_source.clone(), NO_STARTUP)),
        ("In use", or(live, NOT_READ)),
    ]
}

/// The command line in one, and the folder that it runs in.
pub(super) fn command(d: &ProcessDetails) -> Option<String> {
    let line = d.command_line.join(" ");
    (!line.is_empty()).then_some(line)
}

pub(super) fn folder(d: &ProcessDetails) -> String {
    d.cwd.clone().unwrap_or_else(|| NOT_READ.into())
}

/// Why the details name no process that started this one.
pub(super) fn no_parents(d: &ProcessDetails) -> String {
    match d.process.parent {
        Some(pid) => format!("Dyno could not find out more about the process that started this one (PID {pid})."),
        None => "Dyno finds no process that started this one. It may have ended.".into(),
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
    let traffic = all.traffic.iter().find(|t| t.pid == pid).map(|t| (t.rx_bps, t.tx_bps));
    let mut notes = Vec::new();
    notes.extend(all.traffic_note.clone().filter(|_| traffic.is_none()));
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
    use dyno_core::process::UnavailableReason;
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
    fn what_was_not_read_says_so() {
        let mut d = details_of(process(10, "editor", 3.0));
        (d.priority, d.affinity, d.efficiency_mode) = (None, None, None);
        (d.threads, d.handles, d.startup_source, d.cwd) = (None, None, None, None);
        d.command_line.clear();
        d.process.started = Measured::unavailable(UnavailableReason::NeedsAdmin);
        let facts = facts(&d, None, 8, Timestamp(1), &british());
        let of = |name| &facts.iter().find(|f| f.0 == name).unwrap().1;
        assert_eq!(of("Started"), "Unavailable: Needs administrator rights to read");
        for name in ["Priority", "Cores", "Efficiency mode"] {
            assert_eq!(of(name), NOT_HERE);
        }
        assert_eq!((of("Threads").as_str(), of("In use").as_str()), (NOTHING, NOT_READ));
        assert_eq!((command(&d), folder(&d).as_str()), (None, NOT_READ));
        assert_eq!(of("Starts with"), NO_STARTUP);
        (d.process.parent, d.parents) = (Some(7), Vec::new());
        assert_eq!(
            no_parents(&d),
            "Dyno could not find out more about the process that started this one (PID 7)."
        );
        d.process.parent = None;
        assert_eq!(no_parents(&d), "Dyno finds no process that started this one. It may have ended.");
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
            "CPU 40 %\nMemory Unavailable: The system does not let Dyno read this process"
        );
        assert_eq!(of("Started"), "1 minute ago");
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
            traffic_note: Some("Not on this system.".into()),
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
