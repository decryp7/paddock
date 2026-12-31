//! One socket: which one it is, and what is known of it, in words.

use super::ports::service;
use crate::pages::words::{self, Short};
use dyno_core::metrics::Reading;
use dyno_core::network::{ConnectionRow, Exposure, ListenerRow, Owner, Proto, SocketState};
use dyno_core::time::Timestamp;

/// What stands in place of the program's name.
pub(super) const NO_OWNER: &str = "Owner unknown";
/// Why nobody can look an address up.
pub(super) const PRIVATE: &str = "This is a private address: there is nothing to look up.";
const NOT_SEEN: &str = "Dyno has only begun to watch.";

/// A connection, or a port that a program listens on.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Socket {
    To(ConnectionRow),
    At(ListenerRow),
}

/// Which socket it is, in every reading. The place in the list is another one as soon as a connection comes or goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Id {
    proto: Proto,
    local: (String, u16),
    remote: Option<(String, u16)>,
    pid: Option<u32>,
    /// Several can be alike in all of this.
    nth: usize,
}

impl Id {
    /// Both have the same ends.
    pub fn same_ends(&self, other: &Id) -> bool {
        (self.proto, &self.local, &self.remote) == (other.proto, &other.local, &other.remote)
    }

    /// The owner of one of them is not known, so it can be the same: the system names it a moment later, or no more once it closes.
    pub fn can_have_one_owner(&self, other: &Id) -> bool {
        self.pid.is_none() || other.pid.is_none()
    }

    /// The owner is known now. From here on the same ends of another program are another socket.
    pub fn learns_owner(&mut self, now: &Id) {
        if now.pid.is_some() {
            *self = now.clone();
        }
    }
}

/// What is known of the name of an address.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Named {
    /// It has none that a name server outside knows.
    Private,
    NotAsked,
    IsAsked,
    /// `None`: the name server knows none.
    Is(Reading<Option<String>>),
}

impl Named {
    /// For the cell of the table.
    pub fn short(&self) -> Short {
        match self {
            Self::Private => Short::Says("Private address".into()),
            Self::NotAsked => Short::NotKnown("Dyno has not asked for it yet.".into()),
            Self::IsAsked => Short::Says("Asking...".into()),
            Self::Is(name) => Short::if_any(name, String::clone),
        }
    }

    /// Where there is room for a sentence.
    fn sentence(&self) -> String {
        match self {
            Self::Private => "Private address".into(),
            Self::NotAsked => "Not asked".into(),
            Self::IsAsked => "Asking...".into(),
            Self::Is(Reading::Available(Some(name))) => name.clone(),
            Self::Is(Reading::Available(None)) => "The name server knows none.".into(),
            Self::Is(Reading::Unavailable(why)) => why.clone(),
        }
    }
}

fn proto(of: Proto) -> &'static str {
    match of {
        Proto::Tcp => "TCP",
        Proto::Udp => "UDP",
    }
}

/// "1.2.3.4:443". The colons of an IPv6 address stand in brackets.
pub(super) fn endpoint(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The state as people read it.
pub(super) fn state(of: SocketState) -> &'static str {
    match of {
        SocketState::Listen => "Listening",
        SocketState::SynSent | SocketState::SynReceived => "Connecting",
        SocketState::Established => "Established",
        SocketState::FinWait | SocketState::Closing => "Closing",
        SocketState::CloseWait => "Close wait",
        SocketState::LastAck => "Last ack",
        SocketState::TimeWait => "Time wait",
        SocketState::Other => "Closed",
    }
}

/// How far a listening port reaches, and what that means.
pub(super) fn reach(of: Exposure) -> (&'static str, &'static str) {
    match of {
        Exposure::AllInterfaces => (
            "Exposed",
            "It listens on every network interface: others in the network reach it unless a firewall blocks that.",
        ),
        Exposure::Interface => ("One interface", "It listens on the address of one network interface."),
        Exposure::Loopback => (
            "Loopback only",
            "It listens on the loopback address: only programs on this computer can connect.",
        ),
    }
}

pub(super) fn owner_name(of: &Owner) -> &str {
    match of {
        Owner::Process { name, .. } => name,
        Owner::Unknown { .. } => NO_OWNER,
    }
}

impl Socket {
    pub fn owner(&self) -> &Owner {
        match self {
            Self::To(c) => &c.owner,
            Self::At(l) => &l.owner,
        }
    }

    pub fn pid(&self) -> Option<u32> {
        match self.owner() {
            Owner::Process { pid, .. } => Some(*pid),
            Owner::Unknown { .. } => None,
        }
    }

    /// Nobody knows whose exposed port it is: the one that deserves a second look.
    pub fn is_odd(&self) -> bool {
        matches!(self, Self::At(l) if l.exposure == Exposure::AllInterfaces) && self.pid().is_none()
    }

    /// The same socket has the same one in the next reading. `nth`: how many before it are alike.
    pub fn id(&self, nth: usize) -> Id {
        let (proto, local, remote) = match self {
            Self::To(c) => (c.proto, (c.local.clone(), c.local_port), Some((c.remote.clone(), c.remote_port))),
            Self::At(l) => (l.proto, (l.local.clone(), l.port), None),
        };
        Id {
            proto,
            local,
            remote,
            pid: self.pid(),
            nth,
        }
    }

    /// "TCP, IPv4".
    pub fn proto(&self) -> String {
        let (of, six) = match self {
            Self::To(c) => (c.proto, c.ipv6),
            Self::At(l) => (l.proto, l.ipv6),
        };
        format!("{}, IPv{}", proto(of), if six { 6 } else { 4 })
    }

    /// What usually runs at the port that others connect to.
    pub fn service(&self) -> String {
        service(match self {
            Self::To(c) => c.remote_port,
            Self::At(l) => l.port,
        })
    }

    /// The other end of a connection, or the address of a port.
    pub fn address(&self) -> String {
        match self {
            Self::To(c) => endpoint(&c.remote, c.remote_port),
            Self::At(l) => endpoint(&l.local, l.port),
        }
    }

    /// How long ago Dyno saw it first, from the time of the reading.
    pub fn since(&self, at: Timestamp) -> Short {
        let first = match self {
            Self::To(c) => c.first_seen,
            Self::At(l) => l.first_seen,
        };
        Short::or(first.map(|first| words::ago(first, at)), NOT_SEEN)
    }

    /// Its line to copy.
    pub fn line(&self) -> String {
        let who = owner_name(self.owner());
        match self {
            Self::To(c) => {
                let (local, remote) = (endpoint(&c.local, c.local_port), endpoint(&c.remote, c.remote_port));
                format!("{} {local} -> {remote} {} ({who})", proto(c.proto), state(c.state))
            }
            Self::At(l) => format!("{} {} ({who})", proto(l.proto), endpoint(&l.local, l.port)),
        }
    }

    /// "Mail to 1.2.3.4", "Mail at port 25".
    pub fn title(&self) -> String {
        let who = owner_name(self.owner());
        match self {
            Self::To(c) => format!("{who} to {}", c.remote),
            Self::At(l) => format!("{who} at port {}", l.port),
        }
    }

    /// All that is known of it.
    pub fn facts(&self, named: &Named, at: Timestamp) -> Vec<(&'static str, String)> {
        let mut facts = match self.owner() {
            Owner::Process { pid, name, path } => vec![
                ("Program", name.clone()),
                ("PID", pid.to_string()),
                (
                    "Path",
                    path.clone().unwrap_or_else(|| "Dyno could not read it, or it has none.".into()),
                ),
            ],
            Owner::Unknown { reason } => vec![("Program", NO_OWNER.into()), ("Why", reason.clone())],
        };
        match self {
            Self::To(c) => {
                facts.push(("Remote", self.address()));
                facts.push(("Host name", named.sentence()));
                facts.extend(c.country.clone().map(|code| ("Registered in", code)));
                if !c.flagged_by.is_empty() {
                    facts.push(("Flagged by", words::list(&c.flagged_by)));
                }
                facts.push(("Service", self.service()));
                facts.push(("Local", endpoint(&c.local, c.local_port)));
                facts.push(("Protocol", self.proto()));
                facts.push(("State", state(c.state).into()));
            }
            Self::At(l) => {
                facts.push(("Address", self.address()));
                facts.push(("Service", self.service()));
                facts.push(("Protocol", self.proto()));
                let (word, means) = reach(l.exposure);
                facts.push(("Reach", format!("{word}. {means}")));
            }
        }
        let since = match self.since(at) {
            Short::NotKnown(why) => format!("Not known: {why}"),
            since => since.text().to_string(),
        };
        facts.push(("First seen", since));
        facts
    }
}
