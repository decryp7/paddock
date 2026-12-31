//! What the page decides, over made-up sockets, and the page in a window in memory.

use super::facts::{reach, state, Named, Socket, NO_OWNER};
use super::list::{remote_words, Shape, ADDRESS};
use super::model::{self, By, Key, Look, Model, Names, Of, Row, Tab, FAILED_FOR};
use super::ports::service;
use super::view::{notes, of_others, summary};
use crate::pages::lines::middle;
use crate::pages::words::Short;
use dyno_core::metrics::Reading;
use dyno_core::network::{ConnectionRow, Exposure, ListenerRow, NetworkSnapshot, Owner, Proto, SocketState};
use dyno_core::network_names::{HostName, MAX_RESOLVE};
use dyno_core::network_traffic::{OthersTraffic, Traffic, TrafficRow};
use dyno_core::read_at::{Newer, ReadAt};
use dyno_core::read_via::ReadVia;
use dyno_core::time::Timestamp;
use gpui::number::Region;
use std::time::{Duration, Instant};

fn owner(pid: u32, name: &str) -> Owner {
    Owner::Process {
        pid,
        name: name.into(),
        path: Some(format!("/made/up/{name}")),
    }
}

fn nobody() -> Owner {
    Owner::Unknown {
        reason: "The system does not say.".into(),
    }
}

fn to(owner: Owner, remote: &str, port: u16) -> ConnectionRow {
    ConnectionRow {
        proto: Proto::Tcp,
        ipv6: remote.contains(':'),
        local: "192.168.1.5".into(),
        local_port: 50_000,
        remote: remote.into(),
        remote_port: port,
        remote_is_loopback: false,
        lookup_ok: !remote.starts_with("192.168."),
        state: SocketState::Established,
        state_label: "ESTABLISHED".into(),
        owner,
        first_seen: None,
        country: None,
        flagged_by: Vec::new(),
    }
}

fn at(owner: Owner, port: u16, exposure: Exposure) -> ListenerRow {
    ListenerRow {
        proto: Proto::Tcp,
        ipv6: false,
        local: "0.0.0.0".into(),
        port,
        exposure,
        owner,
        first_seen: None,
    }
}

fn read(connections: Vec<ConnectionRow>, listeners: Vec<ListenerRow>) -> NetworkSnapshot {
    NetworkSnapshot {
        at: Timestamp(1_000_000),
        connections,
        listeners,
        ..NetworkSnapshot::default()
    }
}

fn model(read: &NetworkSnapshot, change: impl FnOnce(&mut Look)) -> Model {
    let mut model = Model::new(Look::default());
    model.came(read);
    model.change(change);
    model
}

/// Each row with blanks for a socket in a group, and a sign for a group.
fn seen(model: &Model) -> Vec<String> {
    let line = |row: &Row| match row {
        Row::Group(g) => format!("{} {} ({})", if g.open { "-" } else { "+" }, g.of.title(), g.count),
        Row::Socket(_, s) => s.address(),
    };
    model.rows().iter().map(line).collect()
}

fn moved(pid: u32, down: f64) -> TrafficRow {
    TrafficRow {
        pid,
        name: "made up".into(),
        rx_bps: down,
        tx_bps: 1.0,
    }
}

fn traffic(rows: Reading<Vec<TrafficRow>>, at: i64) -> ReadAt<Traffic> {
    let traffic = Traffic {
        rows,
        via: ReadVia::Local,
        others: None,
    };
    ReadAt::new(traffic, Timestamp(at))
}

#[test]
fn groups_are_the_largest_first_and_what_is_folded_stays_so() {
    let all = read(
        vec![
            to(owner(1, "mail"), "9.9.9.9", 25),
            to(owner(2, "web"), "9.9.9.9", 443),
            to(owner(2, "web"), "8.8.8.8", 443),
            to(nobody(), "7.7.7.7", 80),
        ],
        Vec::new(),
    );
    let mut list = model(&all, |_| {});
    let open = [
        "- web (2)",
        "9.9.9.9:443",
        "8.8.8.8:443",
        "- mail (1)",
        "9.9.9.9:25",
        "- Owner unknown (1)",
        "7.7.7.7:80",
    ];
    assert_eq!(seen(&list), open);
    list.toggle(&Of::Program("web".into()));
    list.came(&all);
    assert_eq!(
        seen(&list),
        ["+ web (2)", "- mail (1)", "9.9.9.9:25", "- Owner unknown (1)", "7.7.7.7:80"]
    );
    list.fold_all();
    assert_eq!(seen(&list), ["+ web (2)", "+ mail (1)", "+ Owner unknown (1)"]);
    list.change(|look| look.by = By::Host);
    assert_eq!(seen(&list)[0], "- 9.9.9.9 (2)", "a host is not the program of its name");
    list.change(|look| look.by = By::Nothing);
    assert_eq!(seen(&list).len(), 4);
    list.open_all();
    list.change(|look| look.by = By::Program);
    assert_eq!(seen(&list), open);
}

/// What the person folded is there again at the next start. A stored text that is damaged folds nothing.
#[test]
fn folded_groups_are_stored_with_their_kind() {
    let folded = [Of::Program("web".into()), Of::Host("web".into()), Of::NoOwner];
    let look = Look {
        folded: folded.clone().into(),
        ..Look::default()
    };
    let mut next = Look::default();
    next.takes(&look.stores());
    assert_eq!(next.folded, folded.into());
    for damaged in [
        serde_json::json!({"folded": 3}),
        serde_json::json!({"folded": [["other", "x"], "program", []]}),
    ] {
        next.takes(damaged.as_object().unwrap());
        assert!(next.folded.is_empty(), "{damaged}");
    }
    let many = Look {
        folded: (0..900).map(|n| Of::Host(n.to_string())).collect(),
        ..Look::default()
    };
    next.takes(&many.stores());
    assert_eq!(next.folded.len(), 500);
}

/// What others reach stands first, then by port, whatever order the agent has.
#[test]
fn exposed_ports_stand_first() {
    let ports = vec![
        at(owner(1, "a"), 22, Exposure::Loopback),
        at(owner(1, "a"), 80, Exposure::Interface),
        at(owner(1, "a"), 8080, Exposure::AllInterfaces),
        at(owner(1, "a"), 443, Exposure::AllInterfaces),
    ];
    let list = model(&read(Vec::new(), ports), |look| {
        look.opens(Tab::Listening);
        look.by = By::Nothing;
    });
    assert_eq!(seen(&list), ["0.0.0.0:443", "0.0.0.0:8080", "0.0.0.0:80", "0.0.0.0:22"]);
    let one = read(Vec::new(), vec![at(nobody(), 443, Exposure::AllInterfaces)]);
    let list = model(&one, |look| look.opens(Tab::Listening));
    let Row::Group(all) = &list.rows()[0] else {
        panic!("a group stands first")
    };
    assert_eq!((all.exposed, all.hosts), (1, 0));
}

#[test]
fn listening_leaves_the_grouping_by_host() {
    let mut look = Look {
        by: By::Host,
        exposed: true,
        ..Look::default()
    };
    assert!(!look.query().exposed_only, "the agent would send no connection at all");
    look.opens(Tab::Listening);
    assert_eq!((look.by, look.query().exposed_only), (By::Program, true));
    look.opens(Tab::Connections);
    assert_eq!(look.by, By::Program);
}

/// The agent knows the owner of a new connection a moment later, and the system names none any more while one closes.
#[test]
fn a_socket_is_the_same_when_only_its_owner_is_not_known() {
    let known = || to(owner(1, "web"), "9.9.9.9", 443);
    let unknown = || to(nobody(), "9.9.9.9", 443);
    let other = || to(owner(2, "mail"), "9.9.9.9", 443);
    for (first, then, found) in [
        (known(), vec![unknown()], Some(NO_OWNER)),
        (unknown(), vec![known()], Some("web")),
        (known(), vec![other()], None),
        // Which of them it is, nobody can say.
        (unknown(), vec![known(), other()], None),
        (known(), vec![to(nobody(), "9.9.9.9", 80)], None),
    ] {
        let mut list = model(&read(vec![first], Vec::new()), |_| {});
        let key = list.rows()[1].key();
        let Key::Socket(id) = &key else { panic!("a socket was chosen") };
        list.came(&read(then, Vec::new()));
        let socket = list.socket(id);
        assert_eq!(socket.as_ref().map(|s| super::facts::owner_name(s.owner())), found);
        assert_eq!(list.place(&key), found.map(|_| 1));
    }
}

/// In a stream of connections the chosen one keeps its key, also when others of the same program come before it.
#[test]
fn a_socket_has_the_same_key_in_every_reading() {
    let mine = to(owner(1, "web"), "9.9.9.9", 443);
    let mut list = model(&read(vec![mine.clone()], Vec::new()), |_| {});
    let key = list.rows()[1].key();
    let others = (0..50).map(|n| to(owner(1, "web"), &format!("8.8.8.{n}"), 443));
    list.came(&read(others.chain([mine.clone()]).collect(), Vec::new()));
    assert_eq!(list.place(&key), Some(51));
    // The same end of another process is another one, and two that are alike in everything are two.
    list.came(&read(vec![to(owner(2, "web"), "9.9.9.9", 443)], Vec::new()));
    assert_eq!(list.place(&key), None);
    list.came(&read(vec![mine.clone(), mine], Vec::new()));
    assert_ne!(list.rows()[1].key(), list.rows()[2].key());
    let Key::Socket(id) = key else { panic!("a socket was chosen") };
    list.fold_all();
    assert!(list.socket(&id).is_some(), "it is there, also when its group is folded");
}

#[test]
fn two_programs_of_one_name_have_one_rate_and_say_so() {
    let mut all = read(
        vec![
            to(owner(1, "web"), "9.9.9.9", 443),
            to(owner(2, "web"), "9.9.9.9", 443),
            to(owner(3, "mail"), "9.9.9.9", 25),
            to(nobody(), "9.9.9.9", 25),
        ],
        Vec::new(),
    );
    all.traffic = Reading::Available(traffic(
        Reading::Available(vec![moved(1, 100.0), moved(2, 20.0), moved(9, 5.0)]),
        all.at.0 - 5_000,
    ));
    let rates = |all: &NetworkSnapshot| {
        let list = model(all, |_| {});
        let rate = |row: &Row| match row {
            Row::Group(g) => Some((g.of.title().to_owned(), g.rate.clone())),
            Row::Socket(..) => None,
        };
        list.rows().iter().filter_map(rate).collect::<Vec<_>>()
    };
    let now = rates(&all);
    let web = now[0].1.clone().unwrap().unwrap();
    assert_eq!((now[0].0.as_str(), web.down, web.up, web.processes), ("web", 120.0, 2.0, 2));
    // Without a row nobody measured it: it isn't 0.
    assert_eq!(now[1].0, "mail");
    let why = now[1].1.clone().unwrap().unwrap_err();
    assert!(why.contains("50 programs"), "{why}");
    assert_eq!(now[2], (NO_OWNER.to_owned(), None));
    // Rates of a time that is over stand nowhere, and the page says why.
    let old = traffic(Reading::Available(vec![moved(1, 100.0)]), all.at.0 - 31_000);
    let failed = traffic(Reading::Available(vec![moved(1, 100.0)]), all.at.0).with_newer(Newer::Failed("The tool is gone.".into()));
    for (traffic, why) in [
        (Reading::Available(old), dyno_core::network::TRAFFIC_IS_READ),
        (Reading::Available(failed), "The tool is gone."),
        (Reading::unavailable("Not on this system."), "Not on this system."),
        (
            Reading::Available(traffic(Reading::unavailable("No rates yet."), all.at.0)),
            "No rates yet.",
        ),
    ] {
        all.traffic = traffic;
        assert_eq!(model::rates(&all), Err(why));
        assert_eq!(rates(&all)[0].1, None, "{why}");
    }
}

#[test]
fn not_asked_failed_and_no_name_are_three_words() {
    let failed = Named::Is(Reading::unavailable("The name server did not answer."));
    let words = [
        Named::Private,
        Named::NotAsked,
        Named::IsAsked,
        Named::Is(Reading::Available(None)),
        failed.clone(),
        Named::Is(Reading::Available(Some("mail.example".into()))),
    ]
    .map(|named| named.short());
    assert_eq!(failed.short(), Short::NotKnown("The name server did not answer.".into()));
    assert_eq!((&words[3], &words[5]), (&Short::Nothing, &Short::Says("mail.example".into())));
    for (i, one) in words.iter().enumerate() {
        assert!(!words[..i].contains(one), "{one:?}");
    }
}

fn named(address: &str, name: Reading<Option<String>>) -> HostName {
    HostName {
        address: address.into(),
        name,
    }
}

/// The name server learns each address that it is asked for.
#[test]
fn names_are_asked_only_after_the_switch_and_only_for_public_addresses() {
    let now = Instant::now();
    let mut many: Vec<_> = (0..70).map(|n| to(owner(1, "web"), &format!("9.9.9.{n}"), 443)).collect();
    many.push(to(owner(2, "mail"), "9.9.9.0", 25));
    many.insert(0, to(owner(1, "web"), "192.168.1.9", 443));
    let mut list = model(&read(many.clone(), Vec::new()), |_| {});
    let mut names = Names::default();
    assert!(names.next(&list, now).is_empty(), "the switch is off");
    assert!(names.one(&many[0]).is_empty(), "nobody outside knows a private address");
    list.change(|look| look.names = true);
    let first = names.next(&list, now);
    assert_eq!(first.len(), MAX_RESOLVE);
    assert!(!first.contains(&"192.168.1.9".to_owned()));
    assert!(names.next(&list, now).is_empty(), "one question at a time");
    let answers = first.iter().map(|a| named(a, Reading::Available(None))).collect();
    names.came(first, Ok(answers), now);
    let rest = names.next(&list, now);
    assert_eq!(rest, (64..70).map(|n| format!("9.9.9.{n}")).collect::<Vec<_>>());
    names.came(rest, Ok(Vec::new()), now);
    // What the answer left out is not known, and not "no name".
    assert!(matches!(names.of(&many[70]), Named::Is(Reading::Unavailable(_))));
    assert_eq!(names.of(&many[1]), Named::Is(Reading::Available(None)));
    assert!(names.next(&list, now).is_empty(), "each only once");
}

// clock: data — the moments are arguments; nothing here waits
#[test]
fn an_address_is_asked_again_after_it_failed() {
    let now = Instant::now();
    let one = to(owner(1, "web"), "9.9.9.9", 443);
    let list = model(&read(vec![one.clone()], Vec::new()), |look| look.names = true);
    let mut names = Names::default();
    let asked = names.next(&list, now);
    names.came(asked.clone(), Err("The agent went away.".into()), now);
    assert_eq!(names.of(&one), Named::Is(Reading::unavailable("The agent went away.")));
    assert!(names.next(&list, now + FAILED_FOR - Duration::from_millis(1)).is_empty());
    assert_eq!(names.next(&list, now + FAILED_FOR), asked);
}

#[test]
fn since_counts_from_the_time_of_the_reading() {
    let mut one = to(owner(1, "web"), "9.9.9.9", 443);
    let since = |one: &ConnectionRow| Socket::To(one.clone()).since(Timestamp(1_000_000));
    assert!(matches!(since(&one), Short::NotKnown(_)));
    one.first_seen = Some(Timestamp(1_000_000 - 300_000));
    assert_eq!(since(&one), Short::Says("5 minutes ago".into()));
}

#[test]
fn a_socket_says_all_that_is_known_of_it() {
    let mut one = to(nobody(), "2a00::1", 443);
    (one.country, one.flagged_by) = (Some("DE".into()), vec!["Mine".into(), "Yours".into()]);
    one.state = SocketState::CloseWait;
    let connection = Socket::To(one);
    let of = |socket: &Socket, name: &str| {
        let facts = socket.facts(&Named::NotAsked, Timestamp(5));
        facts.into_iter().find(|f| f.0 == name).map(|f| f.1)
    };
    for (name, wanted) in [
        ("Program", "Owner unknown"),
        ("Why", "The system does not say."),
        ("Remote", "[2a00::1]:443"),
        ("Host name", "Not asked"),
        ("Registered in", "DE"),
        ("Flagged by", "Mine and Yours"),
        ("Service", "443, HTTPS"),
        ("Local", "192.168.1.5:50000"),
        ("Protocol", "TCP, IPv6"),
        ("State", "Close wait"),
        ("First seen", "Not known: Dyno has only begun to watch."),
    ] {
        assert_eq!(of(&connection, name).as_deref(), Some(wanted), "{name}");
    }
    assert_eq!(
        connection.line(),
        "TCP 192.168.1.5:50000 -> [2a00::1]:443 Close wait (Owner unknown)"
    );
    let port = Socket::At(at(owner(7, "node"), 3000, Exposure::AllInterfaces));
    assert_eq!(port.line(), "TCP 0.0.0.0:3000 (node)");
    assert_eq!(of(&port, "PID").as_deref(), Some("7"));
    assert!(of(&port, "Reach").unwrap().starts_with("Exposed. "));
    assert_eq!((of(&port, "Host name"), of(&port, "State")), (None, None));
    // Only an exposed port that nobody can name stands out.
    assert!(!port.is_odd() && Socket::At(at(nobody(), 1, Exposure::AllInterfaces)).is_odd());
    assert!(!Socket::At(at(nobody(), 1, Exposure::Loopback)).is_odd());
}

#[test]
fn the_numbers_above_count_what_the_tab_shows() {
    let region = Region::new("en-GB").unwrap();
    let all = read(
        vec![
            to(owner(1, "web"), "9.9.9.9", 443),
            to(owner(2, "web"), "8.8.8.8", 443),
            to(nobody(), "8.8.8.8", 1),
        ],
        vec![at(nobody(), 5, Exposure::AllInterfaces), at(owner(1, "web"), 6, Exposure::Loopback)],
    );
    let says = |tab| summary(&all, tab, &region).replace('\u{a0}', " ");
    assert_eq!(says(Tab::Connections), "3 connections, 1 program, 2 remote hosts");
    assert_eq!(says(Tab::Listening), "2 listening ports, 1 exposed, 1 with an unknown owner");
    assert_eq!(model::own_address(&all), Some("192.168.1.5"));
    let mut near = all.connections[0].clone();
    for local in ["127.0.0.1", "::1", "fe80::1", "0.0.0.0", "no address"] {
        near.local = local.into();
        assert_eq!(model::own_address(&read(vec![near.clone()], Vec::new())), None, "{local}");
    }
}

/// Nothing found is not nothing there, and a program needs no column when its group says it.
#[test]
fn the_columns_and_the_empty_words_follow_the_look() {
    let mut look = Look::default();
    let ids = |look: &Look| Shape::of(look).columns().iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&look), ["remote", "service", "protocol", "state", "since"]);
    (look.by, look.names) = (By::Nothing, true);
    assert_eq!(ids(&look), ["program", "remote", "host", "service", "protocol", "state", "since"]);
    look.opens(Tab::Listening);
    assert_eq!(ids(&look), ["program", "service", "address", "protocol", "since"]);
    let hidden = "Dyno sees no program that others can reach. Loopback is hidden.";
    assert_eq!(Shape::of(&look).empty(), hidden, "a program may listen for this computer alone");
    look.loopback = true;
    assert_eq!(Shape::of(&look).empty(), "Dyno sees no program that listens.");
    look.country = Some("DE".into());
    assert_eq!(
        Shape::of(&look).empty(),
        "Dyno sees no program that listens.",
        "a port has no country"
    );
    look.exposed = true;
    assert_eq!(Shape::of(&look).empty(), "No listening port matches these filters.");
    look.opens(Tab::Connections);
    assert_eq!(Shape::of(&look).empty(), "No connection matches these filters.");
    look.country = None;
    assert_eq!(Shape::of(&look).empty(), "Dyno sees no connection.");
    look.loopback = false;
    let hidden = "Dyno sees no connection to another computer. Loopback is hidden.";
    assert_eq!(Shape::of(&look).empty(), hidden);
    assert_eq!(service(22), "22, SSH");
}

/// The signs beside an address are words too, and both ends of a long address are seen.
#[test]
fn the_words_of_an_address_a_state_and_the_others() {
    let mut one = to(owner(1, "web"), "9.9.9.9", 443);
    assert_eq!(remote_words(&one), "9.9.9.9:443");
    (one.country, one.flagged_by) = (Some("IE".into()), vec!["Work blocklist".into()]);
    assert_eq!(remote_words(&one), "9.9.9.9:443, registered in IE, flagged by Work blocklist");
    assert_eq!(middle("10.0.0.8", ADDRESS), "10.0.0.8");
    assert_eq!(middle("2001:db8:1:2:3:4:5:6:7:8:9:a", ADDRESS), "2001:db8:1…3:4:5:6:7:8:9:a");
    for (of, says) in [
        (SocketState::Established, "Established"),
        (SocketState::TimeWait, "Time wait"),
        (SocketState::SynSent, "Connecting"),
    ] {
        assert_eq!(state(of), says);
    }
    let words = [Exposure::AllInterfaces, Exposure::Interface, Exposure::Loopback].map(|of| reach(of).0);
    assert_eq!(words, ["Exposed", "One interface", "Loopback only"]);
    let others = OthersTraffic {
        programs: 2,
        bytes_in: 2_048,
        bytes_out: 1_024,
    };
    let says = of_others(&others, &Region::new("en-GB").unwrap()).replace('\u{a0}', " ");
    assert_eq!(
        says,
        "Other users and ended programs: 2 programs, ↓ 2 KB ↑ 1 KB in total since they started."
    );
}

/// Why a part is missing stands above the rows, or the list looks whole.
#[test]
fn the_note_about_a_partial_table_is_shown() {
    let region = Region::new("en-GB").unwrap();
    let says = |all: &NetworkSnapshot| {
        let notes = notes(all, &region).into_iter();
        notes.map(|n| (n.id, n.words.replace('\u{a0}', " "))).collect::<Vec<_>>()
    };
    let mut all = read(Vec::new(), Vec::new());
    assert_eq!(says(&all), []);
    all.note = Some("The system refused a part.".into());
    (all.truncated, all.unknown_owners) = (1, 3);
    let wanted = [
        ("network-partial", "The list may not have everything. The system refused a part."),
        (
            "network-cut",
            "1 more row is left out of the list. Search for something to see fewer.",
        ),
        ("network-owners", "3 sockets have an owner that the system does not tell Dyno."),
    ];
    assert_eq!(says(&all), wanted.map(|(id, words)| (id, words.to_owned())));
}

mod in_a_window {
    use super::super::facts::PRIVATE;
    use super::super::view::{of_others, show_country, Sockets, OFTEN, PAUSE};
    use crate::app::tests::Stage;
    use crate::data::Asked;
    use crate::pages::sizes;
    use dyno_core::metrics::Reading;
    use dyno_core::network::{NetworkQuery, NetworkSnapshot, Proto, SocketRow, SocketState};
    use dyno_core::network_traffic::{OthersTraffic, Traffic};
    use dyno_core::ports::PlatformError;
    use dyno_core::process::ProcessSample;
    use dyno_core::read_at::{ReadAt, Wants};
    use dyno_core::read_via::ReadVia;
    use dyno_platform::fake::FakeOp;
    use gpui::number::Region;
    use gpui::test_support::Page;
    use gpui::TestAppContext;
    use paddock_desktop::{dialogs, layout};

    fn process(pid: u32, name: &str) -> ProcessSample {
        let mut p = dyno_platform::fake::process(pid, name, 1.0);
        p.exe = Some(crate::app::tests::path(&format!("made/up/{name}")));
        p
    }

    fn to(pid: Option<u32>, remote: &str, port: u16) -> SocketRow {
        SocketRow {
            proto: Proto::Tcp,
            local: "192.168.1.5".parse().unwrap(),
            local_port: 50_000,
            remote: Some((remote.parse().unwrap(), port)),
            inode: None,
            state: SocketState::Established,
            pid,
        }
    }

    fn at(pid: Option<u32>, local: &str, port: u16) -> SocketRow {
        SocketRow {
            local: local.parse().unwrap(),
            local_port: port,
            remote: None,
            state: SocketState::Listen,
            ..to(pid, "9.9.9.9", 1)
        }
    }

    fn stage(cx: &TestAppContext, sockets: Vec<SocketRow>) -> (Stage, Page) {
        let stage = Stage::new(cx);
        stage.agent.fake.with(|s| {
            s.processes = vec![process(10, "web"), process(11, "mail")];
            s.sockets = sockets;
        });
        let main = opened(&stage);
        (stage, main)
    }

    fn opened(stage: &Stage) -> Page {
        let main = stage.main();
        main.resize(1400.0, 900.0);
        stage.until("the agent knows the programs", || {
            let shared = stage.agent.shared();
            let core = shared.core.lock().unwrap();
            core.latest.processes.iter().any(|p| p.name == "web")
        });
        main.click("network");
        stage.until("the list is there", || main.shows("row-0"));
        main
    }

    /// The page asks again every two seconds. The agent keeps its look at the system for a moment.
    fn later(stage: &Stage, what: &str, holds: impl Fn() -> bool) {
        stage.until(what, || {
            stage.cx.executor().advance_clock(OFTEN);
            stage.cx.run_until_parked();
            holds()
        });
    }

    fn copied(stage: &Stage) -> Option<String> {
        stage.cx.read(|cx| cx.read_from_clipboard()).and_then(|c| c.text())
    }

    #[gpui::test]
    fn a_stream_of_connections_does_not_move_the_chosen_row(cx: &mut TestAppContext) {
        let mine = to(Some(10), "9.9.9.9", 443);
        let (stage, main) = stage(cx, vec![mine.clone()]);
        main.click("row-1");
        assert!(main.shows("web to 9.9.9.9"));
        let mut all: Vec<_> = (1..5).map(|n| to(Some(10), &format!("1.1.1.{n}"), 443)).collect();
        all.push(mine);
        stage.agent.fake.with(|s| s.sockets = all.clone());
        later(&stage, "the others are there", || main.shows("row-5"));
        assert!(main.shows("web to 9.9.9.9"));
        main.click("socket-copy");
        assert_eq!(copied(&stage).unwrap(), "TCP 192.168.1.5:50000 -> 9.9.9.9:443 Established (web)");
        // While it closes, the system names no owner any more. The panel stays with it.
        all.last_mut().unwrap().pid = None;
        stage.agent.fake.with(|s| s.sockets = all.clone());
        later(&stage, "its owner is not known", || main.shows("Owner unknown to 9.9.9.9"));
        assert!(main.shows("socket-copy") && !main.shows("network-says"));
        // It is gone: the panel closes and says so, and shows no other one in its place.
        all.pop();
        stage.agent.fake.with(|s| s.sockets = all);
        later(&stage, "it is gone", || {
            main.shows("Owner unknown to 9.9.9.9 is no longer in the list.")
        });
        assert!(!main.shows("socket-copy"));
        main.click("dismiss");
        assert!(!main.shows("network-says"));
    }

    #[gpui::test]
    fn the_panel_stays_with_the_program_that_turned_out_to_own_the_socket(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(None, "9.9.9.9", 443)]);
        main.click("row-1");
        assert!(main.shows("Owner unknown to 9.9.9.9"));
        let is_of = |pid| stage.agent.fake.with(|s| s.sockets = vec![to(Some(pid), "9.9.9.9", 443)]);
        is_of(10);
        later(&stage, "its owner is known", || main.shows("web to 9.9.9.9"));
        is_of(11);
        later(&stage, "another program has the same port", || {
            main.shows("web to 9.9.9.9 is no longer in the list.")
        });
        assert!(!main.shows("socket-copy"));
    }

    #[gpui::test]
    fn a_menu_that_is_open_acts_on_its_own_row_after_the_next_reading(cx: &mut TestAppContext) {
        let mine = to(Some(10), "9.9.9.9", 443);
        let (stage, main) = stage(cx, vec![mine.clone()]);
        main.click("more-1");
        assert!(main.shows("Copy address"));
        stage.agent.fake.with(|s| s.sockets = vec![to(Some(10), "1.1.1.1", 443), mine]);
        later(&stage, "the other one is there", || main.shows("row-2"));
        main.click("Copy address");
        assert_eq!(copied(&stage).as_deref(), Some("9.9.9.9"));
    }

    /// Every name in the list comes from outside.
    #[gpui::test]
    fn text_from_a_list_is_never_a_link_or_markup(cx: &mut TestAppContext) {
        const NAME: &str = "<b>x</b> [y](https://made.up)";
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        stage.agent.fake.with(|s| s.processes[0].name = NAME.into());
        later(&stage, "the new name is there", || {
            main.shows(&format!("{NAME}: 1\u{a0}connection, 1\u{a0}host"))
        });
        main.click("row-1");
        assert!(main.shows(&format!("{NAME} to 9.9.9.9")));
    }

    #[gpui::test]
    fn a_private_address_can_not_be_looked_up_and_says_why(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "192.168.1.9", 443)]);
        main.click("row-1");
        assert!(main.shows(PRIVATE));
        main.click("resolve").click("look-up");
        // Also in the menu, away from the panel, whose button has the same words.
        main.press("escape").click("more-1").click("Ask for the host name");
        stage.cx.run_until_parked();
        assert_eq!(stage.agent.fake.with(|s| s.names_asked.clone()), Vec::<std::net::IpAddr>::new());
        assert_eq!(stage.cx.opened_url(), None);
    }

    /// The switch is off until the person turns it on, and each address is asked for once.
    #[gpui::test]
    fn names_come_only_after_the_person_wants_them(cx: &mut TestAppContext) {
        let (public, private) = ("9.9.9.9", "192.168.1.9");
        let (stage, main) = stage(cx, vec![to(Some(10), public, 443), to(Some(11), private, 25)]);
        let address: std::net::IpAddr = public.parse().unwrap();
        stage.agent.fake.with(|s| s.names.insert(address, Ok(Some("made.up".into()))));
        let asked = || stage.agent.fake.with(|s| s.names_asked.clone());
        assert!(!main.shows("title-host") && asked().is_empty());
        main.click("host-names");
        assert!(main.shows("title-host"));
        for row in ["row-1", "row-3"] {
            main.click(row);
            let ends = ["Host name: made.up", "Host name: Private address"];
            stage.until("its name is there", || ends.iter().any(|end| main.shows(end)));
        }
        assert_eq!(asked(), [address]);
        main.click("host-names");
        assert!(!main.shows("title-host"));
    }

    /// The menu leads to the dialog with the file of this program. Nothing is sent before a click there.
    #[gpui::test]
    fn the_hash_is_that_of_the_programs_own_file(cx: &mut TestAppContext) {
        const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let file = tmp.path().join("web");
        std::fs::write(&file, "abc").unwrap();
        let stage = Stage::new(cx);
        stage.agent.fake.with(|s| {
            s.processes = vec![process(10, "web")];
            s.processes[0].exe = Some(file.to_str().unwrap().into());
            s.sockets = vec![to(Some(10), "9.9.9.9", 443)];
        });
        let main = opened(&stage);
        main.click("more-1").click("Search file hash on VirusTotal...");
        let id = main.window().window_id();
        let dialog = || stage.cx.read(|cx| dialogs::blocking(id, cx));
        stage.until("the dialog is open", || dialog().is_some());
        let page = Page::new("dialog", dialog().unwrap(), &stage.cx);
        stage.until("the hash is there", || page.shows("hash-copy"));
        page.click("hash-copy");
        assert_eq!(copied(&stage).as_deref(), Some(ABC));
        assert_eq!(stage.cx.opened_url(), None);
        page.click("hash-close");
    }

    #[gpui::test]
    fn show_process_finds_the_process(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(11), "9.9.9.9", 25)]);
        main.click("more-1").click("Show process");
        stage.until("its page is there", || main.shows("cpu Mail: 1\u{a0}%"));
        assert!(!main.shows("cpu Web: 1\u{a0}%"));
    }

    #[gpui::test]
    fn a_country_from_the_map_filters_and_can_be_taken_off(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        main.click("tab-listening").click("dashboard");
        stage.cx.update(|cx| show_country("DE", cx));
        // The tests have no database of the locations, so no address is in any country.
        stage.until("only this country", || main.shows("table-message") && !main.shows("row-0"));
        assert!(main.shows("one-country"));
        main.click("all-countries");
        stage.until("all are there again", || main.shows("row-1"));
        assert!(!main.shows("one-country"));
    }

    /// The buttons above the ports stand side by side, each with its words in one line.
    #[gpui::test]
    fn what_chooses_the_ports_shares_one_row(cx: &mut TestAppContext) {
        let (_stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443), at(None, "0.0.0.0", 8080)]);
        main.click("tab-listening");
        let all = [
            "tab-connections",
            "tab-listening",
            "network-search",
            "proto-all",
            "proto-tcp",
            "proto-udp",
            "by-program",
            "by-nothing",
            "open-groups",
            "fold-groups",
            "show-loopback",
            "exposed-only",
        ];
        for width in [1280.0, 1240.0] {
            main.resize(width, 800.0);
            let places = all.map(|id| main.bounds(id).unwrap_or_else(|| panic!("{id}")));
            let middles = places.map(|b| f32::from(b.center().y));
            assert!(
                middles.iter().all(|y| (y - middles[0]).abs() <= 2.0),
                "at {width}: {middles:?} {places:?}"
            );
            // The field has no words that could wrap, and room around it.
            let mut words = all.iter().zip(places).filter(|(id, _)| **id != "network-search");
            assert!(words.all(|(_, b)| f32::from(b.size.height) < 40.0), "at {width}: {places:?}");
        }
    }

    /// A wide window gives its room to the addresses first.
    #[gpui::test]
    fn the_service_is_no_wider_than_the_address(cx: &mut TestAppContext) {
        let (_stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        main.resize(1920.0, 1080.0);
        let wide = |id: &str| f32::from(main.bounds(id).unwrap().size.width);
        assert!(wide("title-service") <= wide("title-remote"));
    }

    #[gpui::test]
    fn the_ports_have_a_list_of_their_own(cx: &mut TestAppContext) {
        let sockets = vec![
            to(Some(10), "9.9.9.9", 443),
            at(Some(10), "127.0.0.1", 9000),
            at(None, "0.0.0.0", 8080),
            at(Some(11), "192.168.1.5", 25),
        ];
        let (stage, main) = stage(cx, sockets);
        assert!(main.shows("1\u{a0}connection, 1\u{a0}program, 1\u{a0}remote host"));
        main.click("row-1");
        assert!(main.shows("socket-copy"));
        sizes::fits_everywhere(&main);
        main.resize(1400.0, 900.0);
        main.click("tab-listening");
        assert!(!main.shows("socket-copy"), "it is not in this list");
        assert!(main.shows("2\u{a0}listening ports, 1\u{a0}exposed, 1\u{a0}with an unknown owner"));
        assert!(main.shows("Owner unknown: 1\u{a0}port, 1\u{a0}exposed") && !main.shows("by-host"));
        main.click("show-loopback");
        stage.until("the loopback port is there", || main.shows("web: 1\u{a0}port"));
        main.click("exposed-only");
        stage.until("only the exposed one", || {
            !main.shows("web: 1\u{a0}port") && !main.shows("mail: 1\u{a0}port")
        });
        assert!(main.shows("Owner unknown: 1\u{a0}port, 1\u{a0}exposed"));
        // Here it would leave out all of them.
        main.click("tab-connections");
        stage.until("the connection is there", || main.shows("web: 1\u{a0}connection, 1\u{a0}host"));
    }

    #[gpui::test]
    fn the_filters_ask_the_agent_and_the_search_waits_for_a_pause(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443), to(Some(11), "8.8.8.8", 25)]);
        assert!(main.shows("row-3"));
        main.click("network-search").type_text("25");
        assert!(main.shows("row-3"), "the person still types");
        stage.cx.executor().advance_clock(PAUSE);
        stage.until("only the mail", || {
            main.shows("mail: 1\u{a0}connection, 1\u{a0}host") && !main.shows("row-2")
        });
        main.click("proto-udp");
        stage.until("nothing is left", || main.shows("table-message") && !main.shows("row-0"));
        // It stays so while the program runs.
        main.click("dashboard").click("network");
        stage.until("nothing is left still", || main.shows("table-message") && !main.shows("row-0"));
        main.click("proto-all").click("clear-search");
        stage.cx.executor().advance_clock(PAUSE);
        stage.until("all are there", || main.shows("row-3"));
        main.click("more-1").click("Search for this address");
        stage.until("only one address", || main.shows("row-1") && !main.shows("row-2"));
    }

    /// Folding is stored, and the groups can be folded and opened with one click each.
    #[gpui::test]
    fn groups_fold_and_stay_so(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443), to(Some(11), "8.8.8.8", 25)]);
        main.click("fold-0");
        assert!(main.shows("row-2") && !main.shows("row-3"));
        let stored = stage.cx.read(|cx| layout::remembered("network", cx)).unwrap();
        assert_eq!(stored["folded"], serde_json::json!([["program", "mail"]]), "for the next start");
        main.click("dashboard").click("network");
        stage.until("the list is there again", || main.shows("row-2"));
        assert!(!main.shows("row-3"));
        main.click("fold-groups");
        assert!(!main.shows("row-2"));
        main.click("open-groups");
        assert!(main.shows("row-3"));
        main.click("by-nothing");
        assert!(main.shows("title-program") && !main.shows("row-2"));
    }

    /// Old sockets stand only where their time and the reason are, and the next agent is asked without a click.
    #[gpui::test]
    fn without_the_agent_the_list_is_old_and_the_next_one_fills_it(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        main.click("row-1");
        stage.agent_goes();
        assert!(main.shows("network-above") && main.shows("row-1"));
        main.click("look-up").click("resolve");
        assert!(!main.shows("network-says"), "nobody is there to ask");
        stage.agent.fake.with(|s| s.sockets.push(to(Some(11), "8.8.8.8", 25)));
        stage.next_agent();
        later(&stage, "the list is of now", || main.shows("row-3") && !main.shows("network-above"));
    }

    #[gpui::test]
    fn a_reading_that_failed_can_be_asked_for_again(cx: &mut TestAppContext) {
        let stage = Stage::new(cx);
        stage
            .agent
            .fake
            .fail(FakeOp::Sockets, PlatformError::Failed("The system gave no list.".into()));
        stage.until("the agent has no earlier look any more", || {
            let shared = stage.agent.shared();
            shared
                .network
                .snapshot(&shared, NetworkQuery::default(), Wants::WhatIsKept)
                .is_err()
        });
        let main = stage.main();
        main.click("network");
        stage.until("the reason is there", || main.shows("Try again"));
        assert!(!main.shows("table-message"), "not known is not none");
        stage.agent.fake.clear_failures();
        main.click("Try again");
        stage.until("the empty list is there", || main.shows("table-message"));
    }

    /// Escape closes the details and the keyboard is on the list again.
    #[gpui::test]
    fn the_keyboard_goes_back_to_the_list(cx: &mut TestAppContext) {
        let (_stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        main.click("row-1").press("tab").press("enter");
        assert!(!main.shows("socket-copy"), "Tab leads into the panel, to its close button");
        // The list hears the keys again without a click.
        main.press("enter");
        assert!(main.shows("socket-copy"));
        main.press("escape");
        assert!(!main.shows("socket-copy") && main.has_keyboard());
        main.click("row-1").click("socket-close");
        assert!(!main.shows("socket-copy") && main.has_keyboard());
    }

    /// No number stands for traffic that nobody could read, and the reason stands there once.
    #[gpui::test]
    fn without_rates_the_page_says_why(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        later(&stage, "the reason is there", || {
            main.shows("The fake machine has no per-process traffic.")
        });
        assert!(main.shows("web: 1\u{a0}connection, 1\u{a0}host") && !main.shows("web: Traffic not listed"));
    }

    /// Left folds, Right opens, and Copy takes the socket that is chosen.
    #[gpui::test]
    fn the_keyboard_folds_and_copies(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        main.click("row-1").press("secondary-c");
        let words = copied(&stage).unwrap();
        assert!(words.starts_with("9.9.9.9:443\t443, HTTPS\tTCP, IPv4\tEstablished"), "{words}");
        main.press("escape").press("up").press("left");
        assert!(!main.shows("row-1"));
        main.press("right");
        assert!(main.shows("row-1") && main.has_keyboard() && !main.shows("socket-copy"));
        main.press("down").press("enter");
        assert!(main.shows("socket-copy"));
    }

    #[gpui::test]
    fn a_public_address_is_looked_up_in_the_browser(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        main.click("row-1");
        assert!(!main.shows(PRIVATE) && stage.cx.opened_url().is_none());
        main.click("look-up");
        stage.until("the browser was asked", || stage.cx.opened_url().is_some());
        assert_eq!(stage.cx.opened_url().as_deref(), Some("https://ipinfo.io/9.9.9.9"));
    }

    /// The page stays in the window, and its last row can be reached.
    #[gpui::test]
    fn the_list_fits_the_window(cx: &mut TestAppContext) {
        let sockets = (1..200).map(|n| to(Some(10), &format!("9.9.9.{n}"), 443)).collect();
        let (_stage, main) = stage(cx, sockets);
        main.click("row-1");
        for (width, height) in [(1920.0, 1080.0), (1280.0, 800.0)] {
            main.resize(width, height);
            main.press("home");
            let title = main.bounds("title-remote").unwrap();
            assert!(main.bounds("row-0").unwrap().top() >= title.bottom());
            main.press("end");
            let last = main.bounds("row-199").unwrap();
            assert!(last.bottom() <= gpui::px(height) && last.right() <= gpui::px(width), "{last:?}");
        }
    }

    /// Another page needs no sockets, so nobody asks the system for them.
    #[gpui::test]
    fn the_page_asks_only_while_it_is_open(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        let gone = PlatformError::Failed("Nobody looks.".into());
        stage.agent.fake.fail_times(FakeOp::Sockets, gone, 1_000);
        let left = || stage.agent.fake.with(|s| s.failures.get(&FakeOp::Sockets).and_then(|f| f.1));
        // It asks again by itself.
        later(&stage, "it was asked", || left() < Some(998));
        main.click("dashboard");
        stage.cx.run_until_parked();
        let asked = left();
        for _ in 0..5 {
            stage.cx.executor().advance_clock(OFTEN);
            stage.cx.run_until_parked();
        }
        let shared = stage.agent.shared();
        let mine = shared.network.snapshot(&shared, NetworkQuery::default(), Wants::Anew);
        assert!(mine.is_err());
        assert_eq!(left(), asked.map(|n| n - 1), "only this test has asked");
    }

    fn moved_by(via: ReadVia, others: Option<OthersTraffic>) -> Reading<ReadAt<Traffic>> {
        let rows = super::traffic(Reading::Available(Vec::new()), 1);
        Reading::Available(rows.map(|read| Traffic { via, others, ..read }))
    }

    /// Puts this where the agent's reading was. The page asks again when the test's clock goes on.
    fn answers(stage: &Stage, change: impl FnOnce(&mut NetworkSnapshot)) {
        stage.cx.update(|cx| {
            Asked::<Sockets>::kept(cx).update(cx, |read, cx| {
                let mut all = read.last_known().cloned().unwrap();
                change(&mut all);
                read.answer(Ok(all), cx);
            });
        });
        stage.cx.run_until_parked();
    }

    /// Who read the owners and the traffic, with the way out that each reason has (610).
    #[gpui::test]
    fn the_lines_about_the_helper_lead_to_its_settings(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(Some(10), "9.9.9.9", 443)]);
        for id in ["owners", "traffic"] {
            for (via, label) in [
                (ReadVia::needs_admin("Why"), "Turn on administrator readings"),
                (ReadVia::needs_update("Why"), "Update the helper"),
            ] {
                answers(&stage, |all| {
                    all.owners_via = if id == "owners" { via.clone() } else { ReadVia::Local };
                    let of_traffic = if id == "traffic" { via } else { ReadVia::Local };
                    all.traffic = moved_by(of_traffic, None);
                });
                assert!(main.shows(label));
                main.click(&format!("{id}-step"));
                stage.cx.run_until_parked();
                let settings = stage.window("settings");
                stage.until("its settings are there", || settings.shows("Not available here"));
                settings.vanish();
            }
        }
        answers(&stage, |all| {
            all.owners_via = ReadVia::Helper;
            let others = OthersTraffic {
                programs: 2,
                bytes_in: 5 << 30,
                bytes_out: 0,
            };
            all.traffic = moved_by(ReadVia::Helper, Some(others));
        });
        assert!(main.shows("owners-helper") && main.shows("traffic-helper"));
        let others = of_others(
            &OthersTraffic {
                programs: 2,
                bytes_in: 5 << 30,
                bytes_out: 0,
            },
            &Region::new("en-GB").unwrap(),
        );
        assert!(
            others.starts_with("Other users and ended programs: 2") && main.shows(&others),
            "{others}"
        );
    }

    /// Each entry of a menu is about its own row, here the second one (629, 636).
    #[gpui::test]
    fn the_menu_of_a_row_is_about_this_row(cx: &mut TestAppContext) {
        let sockets = vec![to(Some(10), "9.9.9.9", 443), to(Some(11), "8.8.8.8", 25)];
        let (stage, main) = stage(cx, sockets);
        main.click("by-nothing");
        // The order is the page's: this row is the one that says so.
        main.click("row-1").click("socket-copy");
        let line = copied(&stage).unwrap();
        let (program, address) = if line.contains("9.9.9.9") {
            ("web", "9.9.9.9")
        } else {
            ("mail", "8.8.8.8")
        };
        main.press("escape");
        assert!(!main.shows("socket-copy"));
        main.press("shift-f10 down enter");
        assert!(main.shows(&format!("{program} to {address}")));
        main.press("escape");
        main.click("more-0").click("Copy as text");
        assert!(!copied(&stage).unwrap().contains(address), "the other row");
        main.click("more-1").click("Copy as text");
        assert_eq!(copied(&stage), Some(line));

        main.click("more-1").click("Look up address in the browser");
        stage.until("the browser was asked", || stage.cx.opened_url().is_some());
        assert_eq!(stage.cx.opened_url(), Some(format!("https://ipinfo.io/{address}")));
        // The panel has a button with the same words, so the keys choose the third entry.
        main.click("more-1").press("down down down enter");
        let asked = || stage.agent.fake.with(|s| s.names_asked.clone());
        stage.until("the system was asked", || !asked().is_empty());
        assert_eq!(asked(), [address.parse::<std::net::IpAddr>().unwrap()]);

        main.click("more-1").click("Search the web...");
        let id = main.window().window_id();
        let dialog = || stage.cx.read(|cx| dialogs::blocking(id, cx));
        stage.until("the dialog is open", || dialog().is_some());
        let page = Page::new("dialog", dialog().unwrap(), &stage.cx);
        stage.until("the words are there", || page.shows("search-for"));
        page.click("search-go");
        stage.until("the browser was asked for the program", || {
            stage.cx.opened_url().is_some_and(|url| !url.contains("ipinfo"))
        });
        let url = stage.cx.opened_url().unwrap();
        assert!(url.contains(program), "{url}");
    }

    /// Both kinds of sockets, with a choice between them, and the ways to group them (618, 636).
    #[gpui::test]
    fn each_choice_shows_what_it_says(cx: &mut TestAppContext) {
        let udp = |socket: SocketRow| SocketRow {
            proto: Proto::Udp,
            state: SocketState::Other,
            ..socket
        };
        let sockets = vec![
            to(Some(10), "9.9.9.9", 443),
            udp(to(Some(11), "8.8.8.8", 53)),
            udp(at(Some(11), "0.0.0.0", 5353)),
        ];
        let (stage, main) = stage(cx, sockets);
        let one = |name: &str| format!("{name}: 1\u{a0}connection, 1\u{a0}host");
        let (web, mail) = (one("web"), one("mail"));
        assert!(main.shows(&web) && main.shows(&mail));
        main.click("proto-udp");
        stage.until("only UDP", || !main.shows(&web) && main.shows(&mail));
        main.click("row-1").click("socket-copy");
        assert!(copied(&stage).unwrap().starts_with("UDP 192.168.1.5:50000 -> 8.8.8.8:53"));
        main.press("escape").click("proto-tcp");
        stage.until("only TCP", || main.shows(&web) && !main.shows(&mail));
        main.click("proto-all");
        stage.until("both", || main.shows(&web) && main.shows(&mail));

        main.click("by-host");
        assert!(main.shows("8.8.8.8: 1\u{a0}connection") && !main.shows(&web));
        main.click("by-program");
        assert!(main.shows(&web) && !main.shows("8.8.8.8: 1\u{a0}connection"));

        main.click("tab-listening").click("proto-tcp");
        stage.until("no port is TCP", || main.shows("table-message"));
        main.click("proto-udp");
        stage.until("the UDP port is there", || main.shows("mail: 1\u{a0}port, 1\u{a0}exposed"));
    }

    /// The note about owners is read once, and the button asks at once (636).
    #[gpui::test]
    fn the_note_goes_and_the_button_reads_again(cx: &mut TestAppContext) {
        let (stage, main) = stage(cx, vec![to(None, "9.9.9.9", 443)]);
        assert!(main.shows("network-owners"));
        main.click("owners-read");
        assert!(!main.shows("network-owners"));
        stage.agent.fake.with(|s| s.sockets.push(to(None, "8.8.8.8", 25)));
        main.click("read-network");
        // The clock of the test stands still, so nobody else asks.
        stage.until("the other one is there", || main.shows("row-2"));
        assert!(!main.shows("network-owners"), "it stays away");
    }
}
