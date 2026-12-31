//! What the map shows of an answer: where each country stands, how strong it is, and the words. No window here.

use super::geometry::{place, way, Place};
use super::world::country;
use crate::pages::words::{count, list};
use dyno_core::geo::{CountryCount, GeoSummary, LocalGroup};
use dyno_core::ip_lookup::AddressClass;
use gpui::number::Region;

/// The least connections of each step of the shades, and its words.
pub(super) const STEPS: [(u32, &str); 5] = [
    (1, "1 to 2"),
    (3, "3 to 9"),
    (10, "10 to 49"),
    (50, "50 to 199"),
    (200, "200 or more"),
];
/// Lines go only to the busiest countries; the others have a dot.
pub(super) const MOST_LINES: usize = 30;
/// More flagged countries than this are counted in one line, because their words would lie over each other.
pub(super) const MOST_WORDS: usize = 3;

/// The step of a country with so many connections.
pub(super) fn step_of(connections: u32) -> usize {
    STEPS.iter().rposition(|(least, _)| connections >= *least).unwrap_or(0)
}

/// How far the dot of a step goes from its middle, in pixels.
pub(super) fn radius(step: usize) -> f32 {
    3.0 + step as f32
}

/// A country that the programs are connected to, and where it stands.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Spot {
    pub code: String,
    pub at: Place,
    pub step: usize,
    pub flagged: bool,
}

/// A line from the own place to a country.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub step: usize,
    pub parts: Vec<Vec<Place>>,
}

/// All that stands on the world.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Scene {
    /// The longitude in the middle: the own one, so that lines go over the edge as little as possible.
    pub middle: f64,
    pub home: Option<Place>,
    /// The busiest first.
    pub spots: Vec<Spot>,
    pub lines: Vec<Line>,
    /// So many countries have a dot and no line.
    pub without_line: usize,
    /// Countries that the map has no place for.
    pub nowhere: Vec<String>,
}

impl Scene {
    pub fn new(of: &GeoSummary) -> Self {
        let home = of.home_country.as_deref().and_then(country);
        let middle = home.map_or(0.0, |home| home.middle.0.round());
        let (known, nowhere): (Vec<_>, Vec<_>) = of.countries.iter().map(|c| (c, country(&c.code))).partition(|(_, on)| on.is_some());
        let known: Vec<_> = known.into_iter().filter_map(|(c, on)| Some((c, on?))).collect();
        let spots = known.iter().map(|(c, on)| Spot {
            code: c.code.clone(),
            at: place(on.middle, middle),
            step: step_of(c.connections),
            flagged: c.flagged > 0,
        });
        let abroad: Vec<_> = known
            .iter()
            .filter(|(_, on)| home.is_some_and(|home| home.code != on.code))
            .collect();
        let lines = home.into_iter().flat_map(|home| {
            abroad.iter().take(MOST_LINES).map(|(c, on)| Line {
                step: step_of(c.connections),
                parts: way(home.middle, on.middle, middle),
            })
        });
        Self {
            middle,
            home: home.map(|home| place(home.middle, middle)),
            spots: spots.collect(),
            lines: lines.collect(),
            without_line: abroad.len().saturating_sub(MOST_LINES),
            nowhere: nowhere.iter().map(|(c, _)| c.name.clone()).collect(),
        }
    }
}

/// "3 connections, 1 flagged by your lists".
pub(super) fn connections(of: &CountryCount, region: &Region) -> String {
    let all = count(of.connections.into(), "connection", "connections", region);
    if of.flagged == 0 {
        return all;
    }
    format!("{all}, {}\u{a0}flagged by your lists", region.number(of.flagged.into(), 0))
}

/// What stands beside a country that is pointed at, below its name.
pub(super) fn about(of: &CountryCount, region: &Region) -> Vec<String> {
    let step = step_of(of.connections);
    let programs = (!of.top_programs.is_empty()).then(|| {
        let more = of.programs.saturating_sub(of.top_programs.len() as u32);
        let more = (more > 0).then(|| count(more.into(), "more program", "more programs", region));
        list(&of.top_programs.iter().cloned().chain(more).collect::<Vec<_>>())
    });
    let network = of
        .includes_content_networks
        .then(|| "Some of it is a content network, which serves from near you.".into());
    let step = format!("Step {} of {} ({})", step + 1, STEPS.len(), STEPS[step].1);
    [Some(connections(of, region)), Some(step), programs, network]
        .into_iter()
        .flatten()
        .collect()
}

/// "Your location: Singapore, from your public IP (via Cloudflare)." The agent knows only the code of the country; its name is there when a
/// connection goes to it.
pub(super) fn home(of: &GeoSummary) -> String {
    let words = of.home_source.trim_end_matches('.');
    let Some(code) = &of.home_country else {
        return format!("{words}.");
    };
    let name = of.countries.iter().find(|c| c.code == *code).map_or(code, |c| &c.name);
    let from = words.strip_prefix("Your location:").unwrap_or(words).trim_start();
    format!("Your location: {name}, {from}.")
}

/// Why the map has no lines, when that isn't plain.
pub(super) fn no_lines(of: &GeoSummary, scene: &Scene) -> Option<String> {
    let has = !of.countries.is_empty() && scene.home.is_none();
    has.then(|| "Dyno doesn't know your own place, so no lines go out from it.".into())
}

/// What the picture leaves out.
pub(super) fn left_out(of: &GeoSummary, scene: &Scene, region: &Region) -> Vec<String> {
    let n = |n: usize, one, many| count(n as u64, one, many, region);
    let lines = (scene.without_line > 0).then(|| {
        let more = n(scene.without_line, "more country has", "more countries have");
        format!("Lines go to the {MOST_LINES} busiest countries; {more} only a dot. The table lists every country.")
    });
    let nowhere = (!scene.nowhere.is_empty()).then(|| {
        let many = n(scene.nowhere.len(), "country is", "countries are");
        format!("{many} not on the map: {}. The table lists every country.", list(&scene.nowhere))
    });
    let cut = (of.truncated > 0).then(|| {
        let many = n(of.truncated as usize, "connection was", "connections were");
        format!("{many} left out, because the system's list was cut short.")
    });
    [lines, nowhere, cut].into_iter().flatten().collect()
}

/// The credit that the licence of the location database asks for. Natural Earth asks for none and gets one.
pub(super) fn credit(of: &GeoSummary) -> String {
    let date = of.db_date.as_ref().map(|date| format!(", database of {date}")).unwrap_or_default();
    format!("IP Geolocation by DB-IP (https://db-ip.com), CC-BY-4.0{date}. Map: Natural Earth, public domain.")
}

fn class(of: AddressClass) -> &'static str {
    match of {
        AddressClass::Public => "public addresses",
        AddressClass::Loopback => "this computer",
        AddressClass::Private => "your local network",
        AddressClass::LinkLocal => "link-local addresses",
        AddressClass::Cgnat => "carrier-grade NAT addresses",
        AddressClass::Multicast => "multicast addresses",
        AddressClass::Special => "special-purpose addresses",
        AddressClass::Reserved => "reserved addresses",
    }
}

/// The connections that have no place in the world, a line for each kind.
pub(super) fn elsewhere(of: &GeoSummary, region: &Region) -> Vec<String> {
    let all = |n: u32| count(n.into(), "connection", "connections", region);
    let group = |g: &LocalGroup| {
        let programs = count(g.programs.into(), "program", "programs", region);
        format!("{} to {}, from {programs}", all(g.connections), class(g.class))
    };
    let unknown = (of.unknown > 0).then(|| {
        if of.database_on {
            format!("{} to public addresses that the location database doesn't know", all(of.unknown))
        } else {
            format!("{} to public addresses, which only a location database can place", all(of.unknown))
        }
    });
    of.local.iter().map(group).chain(unknown).collect()
}
