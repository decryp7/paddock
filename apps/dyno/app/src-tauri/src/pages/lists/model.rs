//! What the page says about the lists. No window here.

use crate::pages::lines::middle;
use crate::pages::words::{ago, count, list, memory, moment};
use dyno_core::intel_lists::{DedupePreview, GeoStatus, IntelStatus, ListSource, ListStatus};
use dyno_core::intel_sub::{Schedule, SubscriptionStatus};
use dyno_core::time::Timestamp;
use gpui::number::Region;
use jiff::tz::TimeZone;

/// The moment, the zone and the way a person reads numbers.
pub(super) struct Reader<'a> {
    pub time: Timestamp,
    pub zone: &'a TimeZone,
    pub region: &'a Region,
}

impl Reader<'_> {
    fn at(&self, ms: i64) -> String {
        moment(Timestamp(ms), self.time, self.zone, self.region)
    }
}

/// "12,400 entries, 300 duplicates removed". Parts that are zero are left out.
pub(super) fn counts(c: &SubscriptionStatus, region: &Region) -> String {
    let n = |n: u32, one, many| count(n.into(), one, many, region);
    let more = [
        (c.duplicates, "duplicate removed", "duplicates removed"),
        (c.covered, "covered by a wider range", "covered by a wider range"),
        (c.skipped, "line not understood", "lines not understood"),
    ];
    let more = more
        .into_iter()
        .filter(|(many, ..)| *many > 0)
        .map(|(many, one, more)| n(many, one, more));
    let parts: Vec<_> = std::iter::once(n(c.entries, "entry", "entries")).chain(more).collect();
    parts.join(", ")
}

/// Whether it is a subscription.
pub(super) fn is_fetched(of: &ListStatus) -> bool {
    matches!(of.source, ListSource::Url { .. })
}

/// What kind of list it is.
pub(super) fn source(of: &ListSource) -> String {
    match of {
        ListSource::Manual => "Typed by you".into(),
        ListSource::File { name } => format!("Imported from {name}"),
        ListSource::Url { url, schedule } => format!("{url}, {}", often(*schedule)),
    }
}

fn often(schedule: Schedule) -> String {
    match schedule {
        Schedule::Manual => "updated only when you ask".into(),
        Schedule::Automatic { every } => match every.get() {
            1 => "updated every hour".into(),
            24 => "updated every day".into(),
            168 => "updated every week".into(),
            hours => format!("updated every {hours} hours"),
        },
    }
}

/// How the last update went. A failed one leaves the entries from before in use, so both times stand there.
pub(super) fn updated(c: &SubscriptionStatus, by: &Reader) -> Vec<String> {
    let last = match c.last_fetched_ms {
        Some(at) => format!("Last updated {}.", ago(Timestamp(at), by.time)),
        None => "Not fetched yet.".into(),
    };
    let failed = c.error.as_ref().map(|why| match c.last_attempt_ms {
        Some(at) => format!("The update at {} failed: {why}", by.at(at)),
        None => format!("The update failed: {why}"),
    });
    [Some(last), failed, c.note.clone()].into_iter().flatten().collect()
}

/// Until when a list can't be updated again, or `None` when it can.
pub(super) fn waits(of: &ListStatus, by: &Reader) -> Option<String> {
    let at = of.next_allowed_ms.filter(|at| *at > by.time.millis())?;
    let at = by.at(at);
    Some(format!("It can be updated again at {at}: a list is fetched once an hour at most."))
}

/// What the person has to know before a list goes.
pub(super) fn goes(of: &ListStatus) -> &'static str {
    match of.source {
        ListSource::Manual => "Its entries stand nowhere else. This can't be undone.",
        ListSource::File { .. } => "The file it came from stays. What you changed in the list can't be brought back.",
        ListSource::Url { .. } => "Dyno no longer fetches it. You can add its address again later.",
    }
}

/// What "Remove duplicates" would do.
pub(super) fn removes(p: &DedupePreview, region: &Region) -> String {
    let n = |n: u32, one, many| count(n.into(), one, many, region);
    let kinds = [
        (p.duplicates, "duplicate", "duplicates"),
        (p.covered, "entry covered by a wider range", "entries covered by a wider range"),
    ];
    let gone = kinds
        .into_iter()
        .filter(|(many, ..)| *many > 0)
        .map(|(many, one, more)| n(many, one, more));
    let gone: Vec<_> = gone.collect();
    if gone.is_empty() {
        return "Nothing to remove: no entry stands there twice, and none is covered by a wider one.".into();
    }
    let (all, stay) = (n(p.before, "entry", "entries"), n(p.after, "entry stays", "entries stay"));
    format!("Of {all}, these go with their notes: {}. {stay}.", list(&gone))
}

/// One of the entries that would go.
pub(super) fn example((gone, stays): &(String, String)) -> String {
    if gone == stays {
        format!("{gone} stands there more than once")
    } else {
        format!("{gone} is covered by {stays}")
    }
}

/// The state of the location databases and of the own place, line by line.
pub(super) fn places(geo: &GeoStatus, by: &Reader) -> Vec<String> {
    let database = match (&geo.db_date, geo.database_on) {
        (Some(date), true) => format!("Location database of {date}."),
        (None, true) => "There is a location database. Its date is not known.".into(),
        (_, false) => "There is no location database yet.".into(),
    };
    let failed = |what: &str, s: &SubscriptionStatus| {
        let why = s.error.as_ref()?;
        let when = s.last_attempt_ms.map(|at| format!(" at {}", by.at(at))).unwrap_or_default();
        Some(format!("The download of the {what} database{when} failed: {why}"))
    };
    let home = geo.home_source.trim_end_matches('.');
    let home = (!home.is_empty()).then(|| format!("{home}."));
    let lines = [Some(database), failed("country", &geo.country), failed("network", &geo.asn), home];
    lines.into_iter().flatten().collect()
}

/// "Match index: 1,204 ranges, 96 KB in memory."
pub(super) fn index(of: &IntelStatus, region: &Region) -> String {
    let ranges = count(of.index_ranges.into(), "range", "ranges", region);
    format!("Match index: {ranges}, {} in memory.", memory(of.index_bytes, region))
}

/// How many lines of the allow list the page shows.
const LINES: usize = 8;

/// The first lines of the allow list, and how many more there are.
pub(super) fn first_lines(text: &str, region: &Region) -> (Vec<String>, Option<String>) {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    // A line can be as long as the whole text.
    let shown = lines.by_ref().take(LINES).map(|l| middle(l, 120)).collect();
    let more = lines.count() as u64;
    let more = (more > 0).then(|| format!("and {}", count(more, "more line", "more lines", region)));
    (shown, more)
}
