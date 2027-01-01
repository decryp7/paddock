//! What the page asks for, and how the answer becomes rows. Nothing here draws or asks.

use super::facts::{Id, Named, Socket, NO_OWNER};
use dyno_core::metrics::Reading;
use dyno_core::network::{ConnectionRow, Exposure, ListenerRow, NetworkQuery, NetworkSnapshot, Proto, TRAFFIC_IS_READ};
use dyno_core::network_names::{HostName, MAX_RESOLVE};
use dyno_core::network_traffic::{OthersTraffic, TrafficRow, MAX_TRAFFIC_ROWS};
use dyno_core::read_at::Newer;
use dyno_core::read_via::ReadVia;
use dyno_core::time::{Timestamp, SECOND};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// So many folded groups are kept for the next start.
const MOST_FOLDED: usize = 500;
/// So many names are kept, before those of addresses that are gone are forgotten.
const MOST_NAMES: usize = 4_096;
/// An address whose question failed is asked for again after this time: the agent doesn't ask the name server sooner.
pub(super) const FAILED_FOR: Duration = Duration::from_secs(30);
/// Rates that are older than this say nothing about the connections beside them. The agent reads them every 8 seconds.
const RATES_COUNT: i64 = 30 * SECOND;

/// Which sockets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Connections,
    Listening,
}

/// What stands together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum By {
    #[default]
    Program,
    Host,
    Nothing,
}

/// What a group is about. A program and an address of the same name are two.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Of {
    Program(String),
    Host(String),
    /// The programs that nobody could name.
    NoOwner,
}

impl Of {
    fn new(socket: &Socket, by: By) -> Option<Self> {
        match (by, socket) {
            (By::Nothing, _) => None,
            (By::Host, Socket::To(c)) => Some(Self::Host(c.remote.clone())),
            (By::Host | By::Program, _) => Some(match socket.owner() {
                dyno_core::network::Owner::Process { name, .. } => Self::Program(name.clone()),
                dyno_core::network::Owner::Unknown { .. } => Self::NoOwner,
            }),
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Program(name) | Self::Host(name) => name,
            Self::NoOwner => NO_OWNER,
        }
    }

    /// The form that is stored, and back.
    fn stored(&self) -> (&'static str, &str) {
        match self {
            Self::Program(name) => ("program", name),
            Self::Host(name) => ("host", name),
            Self::NoOwner => ("no-owner", ""),
        }
    }

    fn from_stored(kind: &str, name: &str) -> Option<Self> {
        match kind {
            "program" => Some(Self::Program(name.into())),
            "host" => Some(Self::Host(name.into())),
            "no-owner" => Some(Self::NoOwner),
            _ => None,
        }
    }
}

/// How the person looks at it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Look {
    pub tab: Tab,
    pub by: By,
    pub loopback: bool,
    pub exposed: bool,
    pub proto: Option<Proto>,
    pub search: String,
    /// Only connections to this country, which the map asks for.
    pub country: Option<String>,
    /// Whether the name server is asked for the names of the addresses. It is off at every start, because it learns each address.
    pub names: bool,
    pub folded: HashSet<Of>,
}

impl Look {
    pub fn opens(&mut self, tab: Tab) {
        self.tab = tab;
        // A listening port has no other end.
        if tab == Tab::Listening && self.by == By::Host {
            self.by = By::Program;
        }
    }

    /// What the agent is asked. "Exposed only" leaves out every connection, so it counts only where the ports are.
    pub fn query(&self) -> NetworkQuery {
        NetworkQuery {
            show_loopback: self.loopback,
            proto: self.proto,
            state: None,
            exposed_only: self.exposed && self.tab == Tab::Listening,
            search: self.search.clone(),
            country: self.country.clone(),
        }
    }

    /// Whether something is left out because the person wants it so.
    pub fn is_narrowed(&self) -> bool {
        let asked = self.query();
        let to_a_country = asked.country.is_some() && self.tab == Tab::Connections;
        asked.proto.is_some() || asked.exposed_only || !asked.search.trim().is_empty() || to_a_country
    }

    /// The folded groups, to store them.
    pub fn stores(&self) -> serde_json::Map<String, serde_json::Value> {
        let mut folded: Vec<_> = self.folded.iter().collect();
        folded.sort();
        folded.truncate(MOST_FOLDED);
        let folded = folded.iter().map(|of| of.stored()).collect::<Vec<_>>();
        serde_json::Map::from_iter([("folded".into(), serde_json::json!(folded))])
    }

    /// Takes the stored ones. What doesn't look like one is left out: then a group stands open.
    pub fn takes(&mut self, stored: &serde_json::Map<String, serde_json::Value>) {
        let folded = stored.get("folded").and_then(|f| f.as_array()).map_or(&[][..], Vec::as_slice);
        self.folded = folded
            .iter()
            .take(MOST_FOLDED)
            .filter_map(|pair| Of::from_stored(pair.get(0)?.as_str()?, pair.get(1)?.as_str()?))
            .collect();
    }
}

/// What a group's programs move each second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rate {
    pub down: f64,
    pub up: f64,
    /// So many processes together.
    pub processes: usize,
}

/// The line over sockets that stand together.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Group {
    pub of: Of,
    pub count: usize,
    pub hosts: usize,
    pub exposed: usize,
    pub open: bool,
    /// `None`: this isn't a program, or no rate of any program is known. Then the page says why.
    pub rate: Option<Result<Rate, String>>,
}

/// Which row it is, in every reading.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Group(Of),
    Socket(Id),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Row {
    Group(Group),
    Socket(Id, Rc<Socket>),
}

impl Row {
    pub fn key(&self) -> Key {
        match self {
            Self::Group(group) => Key::Group(group.of.clone()),
            Self::Socket(id, _) => Key::Socket(id.clone()),
        }
    }
}

/// The rows, as the look wants them.
#[derive(Debug, Clone, Default)]
pub(super) struct Model {
    look: Look,
    connections: Vec<(Id, Rc<Socket>)>,
    ports: Vec<(Id, Rc<Socket>)>,
    rates: Option<Vec<TrafficRow>>,
    /// When the sockets were read.
    pub at: Timestamp,
    rows: Vec<Row>,
}

impl Model {
    pub fn new(look: Look) -> Self {
        Self { look, ..Self::default() }
    }

    pub fn look(&self) -> &Look {
        &self.look
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn change(&mut self, change: impl FnOnce(&mut Look)) {
        change(&mut self.look);
        self.arrange();
    }

    pub fn came(&mut self, read: &NetworkSnapshot) {
        self.connections = numbered(read.connections.iter().cloned().map(Socket::To));
        let mut ports = read.listeners.clone();
        ports.sort_by_key(|l| (reaches(l), l.port));
        self.ports = numbered(ports.into_iter().map(Socket::At));
        self.rates = rates(read).ok().map(<[TrafficRow]>::to_vec);
        self.at = read.at;
        self.arrange();
    }

    fn sockets(&self) -> &[(Id, Rc<Socket>)] {
        match self.look.tab {
            Tab::Connections => &self.connections,
            Tab::Listening => &self.ports,
        }
    }

    fn arrange(&mut self) {
        let mut groups: HashMap<Of, Vec<&(Id, Rc<Socket>)>> = HashMap::new();
        let mut rows = Vec::new();
        for one in self.sockets() {
            match Of::new(&one.1, self.look.by) {
                Some(of) => groups.entry(of).or_default().push(one),
                None => rows.push(Row::Socket(one.0.clone(), one.1.clone())),
            }
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        let order = |of: &Of| (of.title().to_lowercase(), of.clone());
        groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| order(&a.0).cmp(&order(&b.0))));
        for (of, sockets) in groups {
            let open = !self.look.folded.contains(&of);
            rows.push(Row::Group(self.group(of, &sockets, open)));
            if open {
                rows.extend(sockets.iter().map(|(id, socket)| Row::Socket(id.clone(), socket.clone())));
            }
        }
        self.rows = rows;
    }

    fn group(&self, of: Of, sockets: &[&(Id, Rc<Socket>)], open: bool) -> Group {
        let hosts: HashSet<&str> = sockets.iter().filter_map(|(_, s)| remote(s)).collect();
        let exposed = |s: &Socket| matches!(s, Socket::At(l) if l.exposure == Exposure::AllInterfaces);
        let rate = matches!(of, Of::Program(_)).then_some(self.rates.as_ref()).flatten();
        Group {
            count: sockets.len(),
            hosts: hosts.len(),
            exposed: sockets.iter().filter(|(_, s)| exposed(s)).count(),
            open,
            rate: rate.map(|rows| rate_of(sockets.iter().filter_map(|(_, s)| s.pid()).collect(), rows)),
            of,
        }
    }

    pub fn place(&self, key: &Key) -> Option<usize> {
        let wanted = match key {
            Key::Group(_) => None,
            Key::Socket(id) => Some(&self.find(id)?.0),
        };
        self.rows.iter().position(|row| match (row, key) {
            (Row::Group(group), Key::Group(of)) => group.of == *of,
            (Row::Socket(id, _), _) => Some(id) == wanted,
            _ => false,
        })
    }

    /// The same socket in this reading. One whose owner is known only now, or no longer, is the same when it is the only one with
    /// these ends.
    fn find(&self, id: &Id) -> Option<&(Id, Rc<Socket>)> {
        let all = self.sockets();
        all.iter().find(|(own, _)| own == id).or_else(|| {
            let mut alike = all.iter().filter(|(own, _)| own.same_ends(id));
            let only = alike.next().filter(|(own, _)| own.can_have_one_owner(id))?;
            alike.next().is_none().then_some(only)
        })
    }

    /// The socket, also when its group is folded.
    pub fn socket(&self, id: &Id) -> Option<Rc<Socket>> {
        self.find(id).map(|(_, socket)| socket.clone())
    }

    /// The socket in this reading; `id` learns its owner, so that it doesn't become the socket of another program later.
    pub fn follow(&self, id: &mut Id) -> Option<Rc<Socket>> {
        let (now, socket) = self.find(id)?;
        id.learns_owner(now);
        Some(socket.clone())
    }

    /// Every connection, whichever tab is open.
    pub fn connections(&self) -> impl Iterator<Item = &ConnectionRow> {
        self.connections.iter().filter_map(|(_, socket)| match &**socket {
            Socket::To(c) => Some(c),
            Socket::At(_) => None,
        })
    }

    pub fn toggle(&mut self, of: &Of) {
        self.change(|look| {
            if !look.folded.remove(of) {
                look.folded.insert(of.clone());
            }
        });
    }

    pub fn open_all(&mut self) {
        self.change(|look| look.folded.clear());
    }

    /// Folds every group that is there. Those that were folded and are not there now stay so.
    pub fn fold_all(&mut self) {
        let all: Vec<Of> = self.sockets().iter().filter_map(|(_, s)| Of::new(s, self.look.by)).collect();
        self.change(|look| look.folded.extend(all));
    }
}

fn remote(socket: &Socket) -> Option<&str> {
    match socket {
        Socket::To(c) => Some(&c.remote),
        Socket::At(_) => None,
    }
}

/// What others reach stands first.
fn reaches(port: &ListenerRow) -> u8 {
    match port.exposure {
        Exposure::AllInterfaces => 0,
        Exposure::Interface => 1,
        Exposure::Loopback => 2,
    }
}

fn numbered(sockets: impl Iterator<Item = Socket>) -> Vec<(Id, Rc<Socket>)> {
    let mut alike: HashMap<Id, usize> = HashMap::new();
    sockets
        .map(|socket| {
            let nth = alike.entry(socket.id(0)).or_default();
            let id = socket.id(*nth);
            *nth += 1;
            (id, Rc::new(socket))
        })
        .collect()
}

/// The processes of a group together. The list has only those that moved something, and of these the busiest.
fn rate_of(pids: HashSet<u32>, rows: &[TrafficRow]) -> Result<Rate, String> {
    let own: Vec<&TrafficRow> = rows.iter().filter(|row| pids.contains(&row.pid)).collect();
    if own.is_empty() {
        return Err(format!(
            "Dyno lists the {MAX_TRAFFIC_ROWS} programs that moved the most in the last few seconds. This one is not among them."
        ));
    }
    Ok(Rate {
        down: own.iter().map(|row| row.rx_bps).sum(),
        up: own.iter().map(|row| row.tx_bps).sum(),
        processes: own.len(),
    })
}

/// What each program moves each second, or why nobody knows it now.
pub(super) fn rates(read: &NetworkSnapshot) -> Result<&[TrafficRow], &str> {
    let traffic = match &read.traffic {
        Reading::Available(traffic) => traffic,
        Reading::Unavailable(why) => return Err(why),
    };
    match (&traffic.value().rows, traffic.newer()) {
        (_, Newer::Failed(why)) | (Reading::Unavailable(why), _) => Err(why),
        // It is from before the page was opened, and the agent reads a newer one now.
        (Reading::Available(_), _) if read.at.since(traffic.at()) > RATES_COUNT => Err(TRAFFIC_IS_READ),
        (Reading::Available(rows), _) => Ok(rows),
    }
}

/// Who read the traffic, and what the programs of other accounts moved.
pub(super) fn traffic_of(read: &NetworkSnapshot) -> Option<(&ReadVia, Option<OthersTraffic>)> {
    let Reading::Available(traffic) = &read.traffic else {
        return None;
    };
    Some((&traffic.value().via, traffic.value().others))
}

/// The address of this computer, as its connections have it. One for this computer alone or for the next cable doesn't say much.
pub(super) fn own_address(read: &NetworkSnapshot) -> Option<&str> {
    let is_plain = |local: &str| {
        // conformance: dropped-error — what is no address isn't shown as one
        let Ok(ip) = local.parse::<std::net::IpAddr>() else { return false };
        !ip.is_loopback() && !ip.is_unspecified() && !matches!(ip, std::net::IpAddr::V6(six) if six.is_unicast_link_local())
    };
    read.connections.iter().map(|c| c.local.as_str()).find(|local| is_plain(local))
}

/// What is known of the names of addresses. A name server outside learns each address that it is asked for, so this alone makes the
/// request: only when the person wants names, and only for public addresses.
#[derive(Default)]
pub(super) struct Names {
    known: HashMap<String, Known>,
}

enum Known {
    IsAsked,
    Is(Reading<Option<String>>, Instant),
}

impl Names {
    pub fn of(&self, connection: &ConnectionRow) -> Named {
        if !connection.lookup_ok {
            return Named::Private;
        }
        match self.known.get(&connection.remote) {
            None => Named::NotAsked,
            Some(Known::IsAsked) => Named::IsAsked,
            Some(Known::Is(name, _)) => Named::Is(name.clone()),
        }
    }

    /// The addresses to ask for next, for the switch. Each is asked for once, and one question is on its way at a time.
    pub fn next(&mut self, model: &Model, now: Instant) -> Vec<String> {
        if !model.look().names || self.known.values().any(|k| matches!(k, Known::IsAsked)) {
            return Vec::new();
        }
        if self.known.len() > MOST_NAMES {
            let there: HashSet<&str> = model.connections().map(|c| c.remote.as_str()).collect();
            self.known.retain(|address, _| there.contains(address.as_str()));
        }
        let open = |address: &str| match self.known.get(address) {
            None => true,
            Some(Known::IsAsked | Known::Is(Reading::Available(_), _)) => false,
            Some(Known::Is(Reading::Unavailable(_), since)) => now.saturating_duration_since(*since) >= FAILED_FOR,
        };
        let mut next: Vec<String> = Vec::new();
        for connection in model.connections().filter(|c| c.lookup_ok && open(&c.remote)) {
            if next.len() == MAX_RESOLVE {
                break;
            }
            if !next.contains(&connection.remote) {
                next.push(connection.remote.clone());
            }
        }
        self.asks(next)
    }

    /// The person wants the name of this one, whatever the switch says.
    pub fn one(&mut self, connection: &ConnectionRow) -> Vec<String> {
        let next = connection.lookup_ok.then(|| connection.remote.clone());
        self.asks(next.into_iter().collect())
    }

    fn asks(&mut self, next: Vec<String>) -> Vec<String> {
        self.known.extend(next.iter().map(|address| (address.clone(), Known::IsAsked)));
        next
    }

    /// The answer about these addresses, or why there is none.
    pub fn came(&mut self, asked: Vec<String>, answer: Result<Vec<HostName>, String>, now: Instant) {
        let (mut names, why) = match answer {
            Ok(names) => (names.into_iter().map(|h| (h.address, h.name)).collect(), None),
            Err(why) => (HashMap::new(), Some(why)),
        };
        for address in asked {
            let missing = || Reading::unavailable(why.as_deref().unwrap_or("The answer does not have this address."));
            let name = names.remove(&address).unwrap_or_else(missing);
            self.known.insert(address, Known::Is(name, now));
        }
    }
}
