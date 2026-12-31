//! The weekly health report: what the week looked like, in numbers and a few sentences.

use crate::disk::volume::is_plumbing_mount;
use crate::forecast::Forecast;
use crate::health::Severity;
use crate::history::{Consumer, HistoryPoint, Retention, Tier};
use crate::issues::Counted;
use crate::metrics::Reading;
use crate::time::{offset_label, to_local, LocalZone, Timestamp};
use crate::units::{bytes, storage};
use serde::{Deserialize, Serialize};

/// The report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyReport {
    /// Start.
    pub from: Timestamp,
    /// End.
    pub to: Timestamp,
    /// Health score at the end of the week.
    pub score: Reading<u32>,
    /// Change against the score at the end of the week before.
    pub score_change: Reading<i32>,
    /// How busy the computer was.
    pub load: Reading<WeekLoad>,
    /// Biggest consumers.
    pub top_apps: Vec<Consumer>,
    /// Why they are not, or not all, of the whole week.
    pub apps_left_out: Option<String>,
    /// App crashes.
    pub crashes: Reading<Counted<u32>>,
    /// How many alarms there were, of Dyno's own limits, of the system's logs and of the person's rules.
    pub alarms: Reading<Counted<u32>>,
    /// A few sentences.
    pub highlights: Vec<String>,
    /// The health score at the hours it was recorded this week, oldest first.
    pub score_trend: Vec<ScorePoint>,
    /// Free space and the forecast per disk.
    pub disks: Vec<ReportDisk>,
    /// The newest of these alarms, newest first (at most [`MAX_LISTED`]).
    pub newest_alarms: Vec<ReportAlarm>,
    /// Hardware notes: time throttled and disks or batteries that need attention, as plain sentences (empty when there
    /// is nothing to say).
    #[serde(default)]
    pub hardware: Vec<String>,
    /// True when the week holds no history, alarms or crashes: a valid report that says so.
    pub nothing_to_report: bool,
}

/// How busy the computer was in a week, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeekLoad {
    /// Average CPU.
    pub avg_cpu: f32,
    /// Highest CPU.
    pub peak_cpu: f32,
    /// Average memory in use.
    pub avg_memory: f32,
}

impl WeekLoad {
    /// Of the week's points. A week without any has no load, which is not a load of 0.
    fn of(points: &[HistoryPoint]) -> Reading<WeekLoad> {
        if points.is_empty() {
            return Reading::unavailable("Dyno has no measurements of this week.");
        }
        let average = |of: fn(&HistoryPoint) -> f32| points.iter().map(of).sum::<f32>() / points.len() as f32;
        Reading::Available(WeekLoad {
            avg_cpu: average(|p| p.cpu),
            peak_cpu: points.iter().map(|p| p.cpu_max).fold(0.0, f32::max),
            avg_memory: average(|p| p.memory),
        })
    }
}

/// Said when nobody asked for the score in a week, or when it is deleted already.
pub const NO_SCORE: &str = "Dyno has no health score of this week.";
/// The same of the week before.
pub const NO_SCORE_BEFORE: &str = "Dyno has no health score of the week before.";

/// Most alarms the report lists.
pub const MAX_LISTED: usize = 20;

/// The health score at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScorePoint {
    /// When it was recorded.
    pub at: Timestamp,
    /// 0-100.
    pub score: u32,
}

/// One disk's free space at the end of the week and where it is heading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportDisk {
    /// Disk name.
    pub disk: String,
    /// Capacity, bytes.
    pub total: u64,
    /// Free bytes at the last reading.
    pub free: u64,
    /// When it will be full at the current trend.
    pub forecast: Forecast,
}

/// An alarm of the week, as it was when it last came up in the week.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportAlarm {
    /// When.
    pub at: Timestamp,
    /// How bad.
    pub severity: Severity,
    /// One line.
    pub title: String,
    /// Detail.
    pub detail: String,
}

/// What the report is built from.
pub struct ReportInput<'a> {
    /// Start.
    pub from: Timestamp,
    /// End.
    pub to: Timestamp,
    /// The week's points (any resolution).
    pub points: &'a [HistoryPoint],
    /// Consumers over the week.
    pub top_apps: Vec<Consumer>,
    /// Why they are not of the whole week (see [`apps_kept`]).
    pub apps_left_out: Option<String>,
    /// Score at the end of the week.
    pub score: Reading<u32>,
    /// Score at the end of the week before.
    pub score_before: Reading<u32>,
    /// Crashes.
    pub crashes: Reading<Counted<u32>>,
    /// Alarms (see [`alarms_counted`]).
    pub alarms: Reading<Counted<u32>>,
    /// Recorded scores this week.
    pub score_trend: Vec<ScorePoint>,
    /// Disks with their forecasts.
    pub disks: Vec<ReportDisk>,
    /// Alarms of the week, newest first. The report lists the first [`MAX_LISTED`].
    pub newest_alarms: Vec<ReportAlarm>,
    /// Hardware notes (see [`hardware_lines`]).
    pub hardware: Vec<String>,
}

/// A volume smaller than this is not a disk that fills up (mounted installer images, helper volumes): the report leaves it out.
/// 256 MiB keeps every real disk, including a small decimal-GB stick, and drops the few-MB images.
pub const MIN_REPORT_DISK_BYTES: u64 = 256 << 20;

/// Temporary folders, which are never a disk to report on (the OS's plumbing mounts come from [`is_plumbing_mount`]).
const TEMP_PREFIXES: &[&str] = &["/private/var/folders", "/var/folders", "/private/tmp", "/tmp", "/var/tmp"];

/// Whether a disk of the history belongs in the report. The engine decides (the page and both exports show what the report holds):
/// never an empty volume, a temporary folder, the OS's helper mounts or a volume too small to fill up. The startup disk is `/`.
/// The history holds no read-only flag, so a large mounted image cannot be told from a disk here.
pub fn is_report_disk(d: &ReportDisk) -> bool {
    let temp = TEMP_PREFIXES
        .iter()
        .any(|p| d.disk == *p || d.disk.strip_prefix(p).is_some_and(|rest| rest.starts_with('/')));
    !temp && !is_plumbing_mount(&d.disk) && d.total >= MIN_REPORT_DISK_BYTES && d.free <= d.total
}

/// From when in the week the use per app is kept (`None`: all of it is deleted), and what is said when that is not the whole week. The store
/// deletes only now and then: what it still has from before counts as deleted, because it is of a few minutes and not of the week.
pub fn apps_kept(from: Timestamp, to: Timestamp, retention: Retention, now: Timestamp) -> (Option<Timestamp>, Option<String>) {
    let kept_from = retention.cutoff(Tier::Minute, now);
    let (days, s) = (
        retention.clamped().minute_days,
        if retention.clamped().minute_days == 1 { "" } else { "s" },
    );
    let kept = format!("Dyno keeps the use per app for {days} day{s}");
    if to <= kept_from {
        (None, Some(format!("{kept}, so the busiest apps of this week are not known.")))
    } else {
        let part = from < kept_from;
        let why = part.then(|| format!("{kept}, so the busiest apps are only of the end of this week."));
        (Some(from.max(kept_from)), why)
    }
}

/// The alarms that were found of a week, and why there may be more. None found while some may be missing is "not known" and no 0.
pub fn alarms_counted(seen: u32, gaps: &[String]) -> Reading<Counted<u32>> {
    let left_out = (!gaps.is_empty()).then(|| gaps.join(" "));
    match left_out {
        Some(why) if seen == 0 => Reading::Unavailable(why),
        left_out => Reading::Available(Counted { seen, left_out }),
    }
}

/// Whether something was seen. Not known is no "yes"; it is said beside it.
fn any(seen: &Reading<Counted<u32>>) -> bool {
    seen.value().is_some_and(|c| c.seen > 0)
}

/// Builds the report.
pub fn weekly(mut i: ReportInput<'_>) -> WeeklyReport {
    i.disks.retain(is_report_disk);
    let load = WeekLoad::of(i.points);
    let score_change = match (&i.score, &i.score_before) {
        (Reading::Available(now), Reading::Available(before)) => Reading::Available(*now as i32 - *before as i32),
        (Reading::Unavailable(why), _) | (_, Reading::Unavailable(why)) => Reading::unavailable(why.clone()),
    };
    let mut highlights = vec![match &load {
        Reading::Available(WeekLoad {
            avg_cpu,
            peak_cpu,
            avg_memory,
        }) => format!("Your computer averaged {avg_cpu:.0}% CPU and {avg_memory:.0}% memory, peaking at {peak_cpu:.0}% CPU."),
        Reading::Unavailable(why) => why.clone(),
    }];
    if let Some(top) = i.top_apps.first() {
        highlights.push(format!("{} was the busiest app ({:.0}% CPU on average).", top.app, top.cpu_avg));
    }
    if let (Some(change), Some(now)) = (score_change.value(), i.score.value()) {
        let points = if change.abs() == 1 { "point" } else { "points" };
        match change {
            1.. => highlights.push(format!("The health score rose by {change} {points} to {now}.")),
            0 => {}
            _ => highlights.push(format!("The health score fell by {} {points} to {now}.", change.unsigned_abs())),
        }
    }
    if let Some(crashes) = i.crashes.value().filter(|c| c.seen > 0) {
        let one = *crashes == Counted { seen: 1, left_out: None };
        let mut words = crashes.words();
        words[..1].make_ascii_uppercase();
        highlights.push(format!(
            "{words} app crash{} {} recorded.",
            if one { "" } else { "es" },
            if one { "was" } else { "were" }
        ));
    }
    for d in &i.disks {
        if let Forecast::FullInDays(days) = d.forecast {
            if days < 60.0 {
                highlights.push(format!("{} will be full in about {days:.0} days at the current rate.", d.disk));
            }
        }
    }
    if let Some(alarms) = i.alarms.value().filter(|a| a.seen > 0) {
        let (were, s) = if alarms.seen == 1 { ("was", "") } else { ("were", "s") };
        highlights.push(format!("There {were} {} alarm{s}.", alarms.words()));
    }
    for h in i.hardware.iter().take(3) {
        highlights.push(h.clone());
    }
    // What isn't known of the crashes and the alarms stands in the report beside the sentence.
    let nothing_to_report =
        i.points.is_empty() && i.newest_alarms.is_empty() && !any(&i.crashes) && !any(&i.alarms) && i.top_apps.is_empty();
    let mut newest_alarms = i.newest_alarms;
    newest_alarms.truncate(MAX_LISTED);
    WeeklyReport {
        from: i.from,
        to: i.to,
        score: i.score,
        score_change,
        load,
        top_apps: i.top_apps,
        apps_left_out: i.apps_left_out,
        crashes: i.crashes,
        alarms: i.alarms,
        highlights,
        score_trend: i.score_trend,
        disks: i.disks,
        newest_alarms,
        hardware: i.hardware,
        nothing_to_report,
    }
}

impl WeeklyReport {
    /// What there is none of in a week with [`Self::nothing_to_report`]. Alarms only when that is known.
    pub fn has_none(&self) -> &'static str {
        match self.alarms.value() {
            Some(Counted { left_out: None, .. }) => "Dyno has no history and no alarms of this week.",
            _ => "Dyno has no history of this week.",
        }
    }
}

fn nothing(r: &WeeklyReport) -> String {
    let mut says = format!("Nothing to report. {}", r.has_none());
    for (name, seen) in [("App crashes", &r.crashes), ("Alarms", &r.alarms)] {
        if !matches!(seen.value(), Some(Counted { left_out: None, .. })) {
            says += &format!(" {name}: {}.", seen_words(seen));
        }
    }
    says
}

/// "3", "at least 3 (Core dumps: ...)", "not known (Core dumps: ...)".
fn seen_words(seen: &Reading<Counted<u32>>) -> String {
    match seen {
        Reading::Available(Counted { seen, left_out: None }) => seen.to_string(),
        Reading::Available(some @ Counted { left_out: Some(why), .. }) => format!("{} ({why})", some.words()),
        Reading::Unavailable(why) => format!("not known ({why})"),
    }
}

/// The week's hardware sentences: minutes spent throttled (by cause) and every disk or battery that needs attention or
/// whose forecast is worth knowing. Nothing alarming without evidence: a forecast with low confidence is mentioned as
/// a hint, never as a warning.
pub fn hardware_lines(
    episodes: &[crate::throttle::ThrottleEpisode],
    from: Timestamp,
    to: Timestamp,
    forecasts: &[crate::lifespan::LifeForecast],
) -> Vec<String> {
    use crate::lifespan::LifeOutcome;
    use crate::time::MINUTE;
    let mut lines = Vec::new();
    let mut by_cause: Vec<(crate::throttle::ThrottleCause, i64)> = Vec::new();
    for e in episodes.iter().filter(|e| e.end.unwrap_or(to) > from && e.start < to) {
        let ms = e.end.unwrap_or(to).min(to).since(e.start.max(from)).max(0);
        match by_cause.iter_mut().find(|(c, _)| *c == e.cause) {
            Some(x) => x.1 += ms,
            None => by_cause.push((e.cause, ms)),
        }
    }
    let total: i64 = by_cause.iter().map(|x| x.1).sum();
    if total >= MINUTE {
        let parts: Vec<String> = by_cause
            .iter()
            .map(|(c, ms)| format!("{} min of {}", ms / MINUTE, c.label().to_lowercase()))
            .collect();
        lines.push(format!(
            "The CPU ran slower than it should for {} min this week ({}).",
            total / MINUTE,
            parts.join(", ")
        ));
    }
    for f in forecasts {
        let name = &f.name;
        match &f.outcome {
            LifeOutcome::AlreadyPastLimit => lines.push(format!("{name}: {}", f.headline)),
            LifeOutcome::Remaining { .. } => lines.push(format!(
                "{name}: {} (confidence {}).",
                f.headline.to_lowercase(),
                f.confidence.word()
            )),
            _ => {}
        }
    }
    lines
}

/// A date as "2026-10-16" in the user's local zone.
pub fn local_date(t: Timestamp, zone: &dyn LocalZone) -> String {
    let (y, m, d, _, _) = civil(to_local(t, zone));
    format!("{y:04}-{m:02}-{d:02}")
}

/// A moment as "2026-10-16 14:05" in the user's local zone.
pub fn local_time(t: Timestamp, zone: &dyn LocalZone) -> String {
    let (y, m, d, hh, mm) = civil(to_local(t, zone));
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}")
}

/// Civil date and time of a wall time in milliseconds since the (local) epoch (Howard Hinnant's days-to-date algorithm).
fn civil(wall: i64) -> (i64, u32, u32, u32, u32) {
    let secs = wall.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, (rem / 3_600) as u32, (rem % 3_600 / 60) as u32)
}

fn forecast_text(f: Forecast) -> String {
    match f {
        Forecast::FullInDays(d) => format!("full in about {d:.0} days"),
        Forecast::NotFilling => "not filling up".to_string(),
        Forecast::NotEnoughData => "not enough history for a forecast".to_string(),
    }
}

fn severity_text(s: Severity) -> &'static str {
    match s {
        Severity::Info => "Info",
        Severity::Warning => "Warning",
        Severity::Critical => "Critical",
    }
}

fn score_line(r: &WeeklyReport) -> String {
    let change = match &r.score_change {
        Reading::Available(0) => "the same as a week ago".into(),
        Reading::Available(c) => format!("{c:+} against a week ago"),
        Reading::Unavailable(why) => format!("change against a week ago not known: {}", why.trim_end_matches('.')),
    };
    match &r.score {
        Reading::Available(s) => format!("Health score {s} ({change})."),
        Reading::Unavailable(why) => format!("Health score not known: {why}"),
    }
}

/// The lines about the load, in both formats.
fn load_lines(load: &Reading<WeekLoad>) -> [String; 2] {
    match load {
        Reading::Available(l) => [
            format!("CPU: {:.0}% on average, peak {:.0}%", l.avg_cpu, l.peak_cpu),
            format!("Memory: {:.0}% in use on average", l.avg_memory),
        ],
        Reading::Unavailable(why) => [format!("CPU: not known ({why})"), format!("Memory: not known ({why})")],
    }
}

/// "20 of 35 alarms are listed, the newest first." `None`: all of them are.
fn cut_line(r: &WeeklyReport) -> Option<String> {
    let (listed, seen) = (r.newest_alarms.len(), r.alarms.value()?.seen);
    (seen as usize > listed).then(|| format!("{listed} of {seen} alarms are listed, the newest first."))
}

/// The report as Markdown (dates and times in the user's local zone, which the heading names).
pub fn to_markdown(r: &WeeklyReport, zone: &dyn LocalZone) -> String {
    let mut o = format!(
        "# Dyno weekly report\n\n{} to {}, local time ({})\n\n",
        local_date(r.from, zone),
        local_date(r.to, zone),
        offset_label(r.to, zone)
    );
    if r.nothing_to_report {
        o.push_str(&format!("{}\n", nothing(r)));
        return o;
    }
    o.push_str("## Highlights\n\n");
    for h in &r.highlights {
        o.push_str(&format!("- {h}\n"));
    }
    o.push_str(&format!("\n## Health\n\n{}\n", score_line(r)));
    if !r.score_trend.is_empty() {
        let line: Vec<String> = r.score_trend.iter().map(|p| p.score.to_string()).collect();
        o.push_str(&format!("\nRecorded scores, oldest first: {}.\n", line.join(", ")));
    }
    let [cpu, memory] = load_lines(&r.load);
    o.push_str(&format!(
        "\n## Resource use\n\n- {cpu}\n- {memory}\n- App crashes: {}\n- Alarms: {}\n",
        seen_words(&r.crashes),
        seen_words(&r.alarms)
    ));
    if !r.top_apps.is_empty() {
        o.push_str("\n## Busiest apps\n\n| App | CPU (average) | Memory (average) |\n| --- | ---: | ---: |\n");
        for a in &r.top_apps {
            o.push_str(&format!("| {} | {:.1}% | {} |\n", md_cell(&a.app), a.cpu_avg, bytes(a.memory_avg)));
        }
    }
    if let Some(why) = &r.apps_left_out {
        o.push_str(&format!("\n{why}\n"));
    }
    if !r.disks.is_empty() {
        o.push_str("\n## Disks\n\n");
        for d in &r.disks {
            o.push_str(&format!(
                "- {}: {} free of {}, {}\n",
                d.disk,
                storage(d.free),
                storage(d.total),
                forecast_text(d.forecast)
            ));
        }
    }
    if !r.hardware.is_empty() {
        o.push_str("\n## Hardware\n\n");
        for h in &r.hardware {
            o.push_str(&format!("- {h}\n"));
        }
    }
    if !r.newest_alarms.is_empty() {
        o.push_str("\n## Alarms\n\n");
        if let Some(cut) = cut_line(r) {
            o.push_str(&format!("{cut}\n\n"));
        }
        for i in &r.newest_alarms {
            o.push_str(&format!(
                "- {} {}: {} ({})\n",
                local_time(i.at, zone),
                severity_text(i.severity),
                i.title,
                i.detail
            ));
        }
    }
    o
}

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

/// Escapes text for HTML (the report holds app names and alarm text from the machine).
pub fn escape_html(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// The report as one self-contained HTML page (no scripts, no remote content; dates in the user's local zone).
pub fn to_html(r: &WeeklyReport, zone: &dyn LocalZone) -> String {
    let e = escape_html;
    let mut o = String::from(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Dyno weekly report</title>\n<style>\n\
         body{font:14px/1.5 system-ui,sans-serif;max-width:46rem;margin:2rem auto;padding:0 1rem;color:#1c1c1e}\n\
         h1{font-size:1.4rem}h2{font-size:1.05rem;margin-top:1.6rem}table{border-collapse:collapse;width:100%}\n\
         th,td{text-align:left;padding:.3rem .5rem;border-bottom:1px solid #ddd}td.n,th.n{text-align:right}\n\
         .muted{color:#666}\n</style>\n</head>\n<body>\n",
    );
    o.push_str(&format!(
        "<h1>Dyno weekly report</h1>\n<p class=\"muted\">{} to {}, local time ({})</p>\n",
        local_date(r.from, zone),
        local_date(r.to, zone),
        offset_label(r.to, zone)
    ));
    if r.nothing_to_report {
        o.push_str(&format!("<p>{}</p>\n</body>\n</html>\n", e(&nothing(r))));
        return o;
    }
    o.push_str("<h2>Highlights</h2>\n<ul>\n");
    for h in &r.highlights {
        o.push_str(&format!("<li>{}</li>\n", e(h)));
    }
    o.push_str(&format!("</ul>\n<h2>Health</h2>\n<p>{}</p>\n", e(&score_line(r))));
    if !r.score_trend.is_empty() {
        let line: Vec<String> = r.score_trend.iter().map(|p| p.score.to_string()).collect();
        o.push_str(&format!(
            "<p class=\"muted\">Recorded scores, oldest first: {}.</p>\n",
            line.join(", ")
        ));
    }
    let [cpu, memory] = load_lines(&r.load);
    o.push_str(&format!(
        "<h2>Resource use</h2>\n<ul>\n<li>{}</li>\n<li>{}</li>\n<li>App crashes: {}</li>\n<li>Alarms: {}</li>\n</ul>\n",
        e(&cpu),
        e(&memory),
        e(&seen_words(&r.crashes)),
        e(&seen_words(&r.alarms))
    ));
    if !r.top_apps.is_empty() {
        o.push_str("<h2>Busiest apps</h2>\n<table>\n<tr><th>App</th><th class=\"n\">CPU (average)</th><th class=\"n\">Memory (average)</th></tr>\n");
        for a in &r.top_apps {
            o.push_str(&format!(
                "<tr><td>{}</td><td class=\"n\">{:.1}%</td><td class=\"n\">{}</td></tr>\n",
                e(&a.app),
                a.cpu_avg,
                bytes(a.memory_avg)
            ));
        }
        o.push_str("</table>\n");
    }
    if let Some(why) = &r.apps_left_out {
        o.push_str(&format!("<p>{}</p>\n", e(why)));
    }
    if !r.disks.is_empty() {
        o.push_str("<h2>Disks</h2>\n<ul>\n");
        for d in &r.disks {
            o.push_str(&format!(
                "<li>{}: {} free of {}, {}</li>\n",
                e(&d.disk),
                storage(d.free),
                storage(d.total),
                forecast_text(d.forecast)
            ));
        }
        o.push_str("</ul>\n");
    }
    if !r.hardware.is_empty() {
        o.push_str("<h2>Hardware</h2>\n<ul>\n");
        for h in &r.hardware {
            o.push_str(&format!("<li>{}</li>\n", e(h)));
        }
        o.push_str("</ul>\n");
    }
    if !r.newest_alarms.is_empty() {
        o.push_str("<h2>Alarms</h2>\n");
        if let Some(cut) = cut_line(r) {
            o.push_str(&format!("<p class=\"muted\">{cut}</p>\n"));
        }
        o.push_str("<ul>\n");
        for i in &r.newest_alarms {
            o.push_str(&format!(
                "<li>{} {}: {} <span class=\"muted\">({})</span></li>\n",
                local_time(i.at, zone),
                severity_text(i.severity),
                e(&i.title),
                e(&i.detail)
            ));
        }
        o.push_str("</ul>\n");
    }
    o.push_str("</body>\n</html>\n");
    o
}

/// The file formats a report can be exported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportFormat {
    /// Markdown (`.md`).
    Markdown,
    /// One HTML page (`.html`).
    Html,
}

impl ReportFormat {
    /// File extension, lower case.
    pub fn extension(self) -> &'static str {
        match self {
            ReportFormat::Markdown => "md",
            ReportFormat::Html => "html",
        }
    }

    /// Renders the report in this format, with dates in the user's local `zone`.
    pub fn render(self, r: &WeeklyReport, zone: &dyn LocalZone) -> String {
        match self {
            ReportFormat::Markdown => to_markdown(r, zone),
            ReportFormat::Html => to_html(r, zone),
        }
    }
}

/// The answer to a save-report request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedReport {
    /// Where the file was written.
    pub path: String,
    /// Its size, bytes.
    pub bytes: u64,
}

/// Checks the destination the user picked, without touching the disk: absolute, no `..`, a name with the format's extension.
pub fn validate_destination(path: &str, format: ReportFormat) -> Result<std::path::PathBuf, String> {
    if path.trim().is_empty() || path.len() > 1024 || path.contains('\0') {
        return Err("Choose where to save the report.".into());
    }
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err("Give the full path of the file to save.".into());
    }
    if crate::disk::has_dot_segment(p) {
        return Err("The save path may not contain \"..\".".into());
    }
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = format.extension();
    if !name.ends_with(&format!(".{ext}")) || name.len() <= ext.len() + 1 {
        return Err(format!("Save the report as a file ending in .{ext}."));
    }
    Ok(p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{FixedZone, DAY};

    const UTC: &FixedZone = &FixedZone::UTC;

    fn seen(crashes: u32) -> Reading<Counted<u32>> {
        Reading::Available(Counted::all(crashes))
    }

    fn input(points: &[HistoryPoint]) -> ReportInput<'_> {
        ReportInput {
            from: Timestamp(0),
            to: Timestamp(1),
            points,
            top_apps: vec![],
            apps_left_out: None,
            score: Reading::Available(80),
            score_before: Reading::unavailable(NO_SCORE_BEFORE),
            crashes: seen(0),
            alarms: seen(0),
            score_trend: vec![],
            disks: vec![],
            newest_alarms: vec![],
            hardware: vec![],
        }
    }

    fn alarm(n: i64) -> ReportAlarm {
        ReportAlarm {
            at: Timestamp(n * 3_600_000),
            severity: Severity::Warning,
            title: format!("Alarm {n}"),
            detail: "detail".into(),
        }
    }

    fn busy_week() -> WeeklyReport {
        let pts = [HistoryPoint {
            cpu: 20.0,
            cpu_max: 80.0,
            memory: 50.0,
            ..Default::default()
        }];
        let mut i = input(&pts);
        i.from = Timestamp(1_760_000_000_000);
        i.to = Timestamp(1_760_604_800_000);
        i.top_apps = vec![Consumer {
            app: "<b>Evil|App</b>".into(),
            cpu_avg: 12.5,
            memory_avg: 2 << 30,
        }];
        i.score_before = Reading::Available(70);
        i.score_trend = vec![
            ScorePoint {
                at: Timestamp(1),
                score: 70,
            },
            ScorePoint {
                at: Timestamp(2),
                score: 80,
            },
        ];
        i.disks = vec![
            ReportDisk {
                disk: "C:".into(),
                total: 500 << 30,
                free: 20 << 30,
                forecast: Forecast::FullInDays(12.0),
            },
            ReportDisk {
                disk: "D:".into(),
                total: 1 << 40,
                free: 1 << 39,
                forecast: Forecast::NotFilling,
            },
            ReportDisk {
                disk: "E:".into(),
                total: 1 << 40,
                free: 1 << 39,
                forecast: Forecast::NotEnoughData,
            },
        ];
        i.newest_alarms = vec![alarm(5)];
        i.alarms = seen(1);
        weekly(i)
    }

    #[test]
    fn nothing_to_report_is_a_valid_report() {
        let r = weekly(input(&[]));
        assert!(r.nothing_to_report);
        let md = to_markdown(&r, UTC);
        assert!(
            md.contains("Nothing to report. Dyno has no history and no alarms of this week."),
            "{md}"
        );
        assert!(!md.contains("## Highlights"));
        assert!(to_html(&r, UTC).contains("Nothing to report"));
        assert!(!to_markdown(&r, UTC).contains("App crashes"));
        // Not known is said, and it is no crash either.
        let mut i = input(&[]);
        i.crashes = Reading::unavailable("Not allowed");
        let r = weekly(i);
        assert!(r.nothing_to_report);
        for text in [to_markdown(&r, UTC), to_html(&r, UTC)] {
            assert!(text.contains("App crashes: not known (Not allowed)."), "{text}");
        }
        // Nor is it "no alarm".
        let mut i = input(&[]);
        i.alarms = Reading::unavailable("Not kept so long");
        let r = weekly(i);
        assert!(r.nothing_to_report);
        for text in [to_markdown(&r, UTC), to_html(&r, UTC)] {
            let says = "Nothing to report. Dyno has no history of this week. Alarms: not known (Not kept so long).";
            assert!(text.contains(says), "{text}");
        }
        // Any one thing makes it a report.
        let mut i = input(&[]);
        i.crashes = seen(1);
        assert!(!weekly(i).nothing_to_report);
    }

    #[test]
    fn noise_volumes_are_not_reported_in_the_page_the_highlights_or_the_exports() {
        // Invented names of the same shape as real noise: a temp folder volume, mounted installer images, a helper volume.
        let disk = |name: &str, total: u64, free: u64, forecast| ReportDisk {
            disk: name.into(),
            total,
            free,
            forecast,
        };
        let mut i = input(&[]);
        i.crashes = seen(1); // a week with something in it, so the exports have their sections
        i.disks = vec![
            disk("/", 500 << 30, 20 << 30, Forecast::FullInDays(12.0)),
            disk("/private/var/folders/ab/cdef0123/T/tmpXYZ", 0, 0, Forecast::NotEnoughData),
            disk("/Volumes/Example Installer", 0, 0, Forecast::NotEnoughData),
            disk("/Volumes/Example App", 55 << 20, 24 << 20, Forecast::NotEnoughData),
            disk("/Volumes/Example Helper", 8 << 20, 5 << 20, Forecast::FullInDays(2.0)),
            disk("/System/Volumes/Preboot", 500 << 30, 400 << 30, Forecast::NotFilling),
            disk("/Volumes/Backup", 4 << 40, 1 << 40, Forecast::NotFilling),
            disk("/Volumes/Small Stick", 512 << 20, 100 << 20, Forecast::NotFilling),
        ];
        let r = weekly(i);
        let names: Vec<&str> = r.disks.iter().map(|d| d.disk.as_str()).collect();
        assert_eq!(names, ["/", "/Volumes/Backup", "/Volumes/Small Stick"]);
        assert!(!r.highlights.iter().any(|h| h.contains("Example Helper")), "{:?}", r.highlights);
        for text in [to_markdown(&r, UTC), to_html(&r, UTC)] {
            assert!(!text.contains("Example") && !text.contains("/private/var"), "{text}");
            assert!(text.contains("Backup"), "missing Backup in: {text}");
        }
    }

    #[test]
    fn alarms_are_capped_and_disks_forecast() {
        let mut i = input(&[]);
        i.newest_alarms = (0..30).map(alarm).collect();
        i.alarms = seen(30);
        let r = weekly(i);
        assert_eq!(r.newest_alarms.len(), MAX_LISTED);
        for text in [to_markdown(&r, UTC), to_html(&r, UTC)] {
            assert!(text.contains("20 of 30 alarms are listed, the newest first."), "{text}");
        }
        assert!(!to_markdown(&busy_week(), UTC).contains("are listed"));
        assert!(r.highlights.iter().any(|h| h == "There were 30 alarms."));
        let r = busy_week();
        assert!(r
            .highlights
            .iter()
            .any(|h| h == "C: will be full in about 12 days at the current rate."));
        assert!(r.highlights.iter().any(|h| h == "There was 1 alarm."));
        assert!(!r.nothing_to_report);
    }

    #[test]
    fn alarms_that_may_be_missing_are_said_and_none_of_them_is_not_known() {
        assert_eq!(alarms_counted(0, &[]), seen(0));
        assert_eq!(alarms_counted(0, &["Gone.".into()]), Reading::unavailable("Gone."));
        let mut i = input(&[]);
        i.alarms = alarms_counted(1, &["Gone.".into(), "Damaged.".into()]);
        let r = weekly(i);
        assert!(
            !r.nothing_to_report && r.highlights.iter().any(|h| h == "There was at least 1 alarm."),
            "{r:?}"
        );
        assert!(to_markdown(&r, UTC).contains("- Alarms: at least 1 (Gone. Damaged.)"));
        assert!(to_html(&r, UTC).contains("<li>Alarms: at least 1 (Gone. Damaged.)</li>"));
    }

    #[test]
    fn markdown_has_every_section_and_escapes_table_cells() {
        let md = to_markdown(&busy_week(), UTC);
        for h in [
            "## Highlights",
            "## Health",
            "## Resource use",
            "## Busiest apps",
            "## Disks",
            "## Alarms",
        ] {
            assert!(md.contains(h), "{h}");
        }
        assert!(md.starts_with("# Dyno weekly report\n\n2025-10-09 to 2025-10-16, local time (UTC)"));
        assert!(md.contains("Health score 80 (+10 against a week ago)."));
        assert!(md.contains("Recorded scores, oldest first: 70, 80."));
        assert!(md.contains("| <b>Evil\\|App</b> | 12.5% | 2.0 GB |"));
        assert!(md.contains("- C:: 21 GB free of 537 GB, full in about 12 days"));
        assert!(md.contains("not filling up") && md.contains("not enough history for a forecast"));
        assert!(md.contains("1970-01-01 05:00 Warning: Alarm 5 (detail)"));
    }

    #[test]
    fn html_escapes_text_from_the_machine_and_has_no_script() {
        let html = to_html(&busy_week(), UTC);
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("&lt;b&gt;Evil|App&lt;/b&gt;"));
        assert!(!html.contains("<b>") && !html.contains("<script"));
        assert!(html.contains("<h2>Disks</h2>") && html.contains("<h2>Alarms</h2>"));
        assert_eq!(escape_html("a&\"'<>"), "a&amp;&quot;&#39;&lt;&gt;");
    }

    #[test]
    fn a_week_without_a_recorded_score_says_so() {
        let pts = [HistoryPoint::default()];
        let mut i = input(&pts);
        i.score = Reading::unavailable(NO_SCORE);
        i.score_before = Reading::Available(70);
        let r = weekly(i);
        assert_eq!(r.score_change, Reading::unavailable(NO_SCORE));
        assert!(to_markdown(&r, UTC).contains("Health score not known: Dyno has no health score of this week."));
    }

    /// 1.1.0 wrote 0 for a change and a load that it did not know, and the page said "no change" and "0 %".
    #[test]
    fn what_a_week_does_not_know_is_said_and_is_no_zero() {
        let mut i = input(&[]);
        i.crashes = seen(1);
        let r = weekly(i);
        assert_eq!(r.score_change, Reading::unavailable(NO_SCORE_BEFORE));
        assert_eq!(r.load.value(), None);
        for text in [to_markdown(&r, UTC), to_html(&r, UTC)] {
            assert!(text.contains("CPU: not known (Dyno has no measurements of this week.)"), "{text}");
            assert!(text.contains("Memory: not known") && !text.contains(": 0%"), "{text}");
            assert!(
                text.contains("Health score 80 (change against a week ago not known: Dyno has no"),
                "{text}"
            );
        }
        let mut same = input(&[]);
        (same.crashes, same.score_before) = (seen(1), Reading::Available(80));
        assert!(to_markdown(&weekly(same), UTC).contains("Health score 80 (the same as a week ago)."));
    }

    #[test]
    fn dates_are_civil_and_local() {
        assert_eq!(local_date(Timestamp(0), UTC), "1970-01-01");
        assert_eq!(local_time(Timestamp(951_782_400_000 + 3_660_000), UTC), "2000-02-29 01:01");
        assert_eq!(local_date(Timestamp(-86_400_000), UTC), "1969-12-31");
        assert_eq!(local_date(Timestamp(1_760_000_000_000), UTC), "2025-10-09");
        // 2025-10-09T08:53:20Z is 16:53 in UTC+8; nine hours earlier it was 19:53 on the 8th in UTC-4.
        assert_eq!(local_time(Timestamp(1_760_000_000_000), &FixedZone(480)), "2025-10-09 16:53");
        assert_eq!(
            local_time(Timestamp(1_760_000_000_000 - 9 * 3_600_000), &FixedZone(-240)),
            "2025-10-08 19:53"
        );
        assert_eq!(offset_label(Timestamp(0), UTC), "UTC");
        assert_eq!(offset_label(Timestamp(0), &FixedZone(480)), "UTC+08:00");
        assert_eq!(offset_label(Timestamp(0), &FixedZone(-570)), "UTC-09:30");
    }

    #[test]
    fn formats_and_destinations() {
        assert_eq!((ReportFormat::Markdown.extension(), ReportFormat::Html.extension()), ("md", "html"));
        assert!(ReportFormat::Html.render(&busy_week(), UTC).contains("<html"));
        assert!(ReportFormat::Markdown.render(&busy_week(), UTC).starts_with("# "));
        let ok = if cfg!(windows) { "C:\\r\\week.MD" } else { "/r/week.MD" };
        assert!(validate_destination(ok, ReportFormat::Markdown).is_ok());
        let wrong = if cfg!(windows) { "C:\\r\\week.md" } else { "/r/week.md" };
        assert!(validate_destination(wrong, ReportFormat::Html).unwrap_err().contains(".html"));
        for bad in ["", " ", "week.md", "/r/../week.md", "/r/.md", "/r/week.md\0"] {
            assert!(validate_destination(bad, ReportFormat::Markdown).is_err() || cfg!(windows), "{bad}");
        }
        assert!(validate_destination(&format!("/{}.md", "a".repeat(2_000)), ReportFormat::Markdown).is_err());
    }

    /// 1.1.0 left the busiest apps out from the third week back, without a word.
    #[test]
    fn a_week_whose_apps_are_deleted_already_says_so() {
        let (now, week) = (Timestamp(100 * DAY), 7 * DAY);
        let kept = |ago: i64, minute_days| {
            let to = now.minus(ago * week);
            let retention = Retention {
                minute_days,
                ..Retention::default()
            };
            apps_kept(to.minus(week), to, retention, now)
        };
        let since = |ago, minute_days| kept(ago, minute_days).0;
        assert_eq!(since(1, 14), Some(now.minus(2 * week)));
        assert_eq!(since(1, 10), Some(now.minus(10 * DAY)));
        // Rows of its last hour can still be there.
        assert_eq!(since(2, 14), None);
        let says = |ago, minute_days| kept(ago, minute_days).1;
        assert_eq!((says(0, 14), says(1, 14)), (None, None));
        let gone = says(2, 14);
        assert!(
            gone.as_deref()
                .is_some_and(|w| w.contains("for 14 days") && w.contains("not known")),
            "{gone:?}"
        );
        let part = says(1, 10);
        assert!(part.as_deref().is_some_and(|w| w.contains("only of the end")), "{part:?}");
        assert!(says(0, 1).is_some_and(|w| w.contains("for 1 day,")));
        let mut old = busy_week();
        (old.top_apps, old.apps_left_out) = (vec![], gone.clone());
        for text in [to_markdown(&old, UTC), to_html(&old, UTC)] {
            assert!(text.contains(gone.as_deref().unwrap()), "{text}");
        }
    }

    #[test]
    fn an_empty_week() {
        let r = weekly(input(&[]));
        assert_eq!(r.highlights, ["Dyno has no measurements of this week."]);
    }

    #[test]
    fn a_full_week() {
        let pts = [
            HistoryPoint {
                cpu: 10.0,
                cpu_max: 50.0,
                memory: 40.0,
                ..Default::default()
            },
            HistoryPoint {
                cpu: 30.0,
                cpu_max: 90.0,
                memory: 60.0,
                ..Default::default()
            },
        ];
        let mut i = input(&pts);
        i.top_apps = vec![Consumer {
            app: "Chrome".into(),
            cpu_avg: 12.0,
            memory_avg: 0,
        }];
        i.score_before = Reading::Available(70);
        i.crashes = seen(2);
        let r = weekly(i);
        let load = WeekLoad {
            avg_cpu: 20.0,
            peak_cpu: 90.0,
            avg_memory: 50.0,
        };
        assert_eq!((r.load, r.score_change), (Reading::Available(load), Reading::Available(10)));
        assert_eq!(r.highlights.len(), 4);
        assert!(r.highlights[2].contains("rose by 10"));
        assert!(r.highlights[3].contains("2 app crashes"));
        let mut i = input(&pts);
        i.score_before = Reading::Available(90);
        i.crashes = seen(1);
        let r = weekly(i);
        assert!(r.highlights.iter().any(|h| h.contains("fell by 10")));
        assert!(r.highlights.iter().any(|h| h.contains("1 app crash was")));
    }

    #[test]
    fn hardware_lines_total_the_week_and_never_overstate() {
        use crate::hardware::Confidence;
        use crate::lifespan::{unavailable, LifeOutcome, LifeSubject};
        use crate::throttle::{ThrottleCause, ThrottleEpisode};
        use crate::time::MINUTE;
        let ep = |s: i64, e: Option<i64>, cause| ThrottleEpisode {
            id: ThrottleEpisode::id_for(Timestamp(s * MINUTE)),
            start: Timestamp(s * MINUTE),
            end: e.map(|m| Timestamp(m * MINUTE)),
            cause,
            avg_lost_percent: 30.0,
            peak_lost_percent: 40.0,
            peak_temperature_c: None,
        };
        let (from, to) = (Timestamp(100 * MINUTE), Timestamp(1_000 * MINUTE));
        let eps = [
            ep(0, Some(110), ThrottleCause::Thermal),     // 10 minutes fall inside the week
            ep(200, Some(220), ThrottleCause::Thermal),   // 20
            ep(990, None, ThrottleCause::Power),          // still running at the end: 10
            ep(2_000, Some(2_100), ThrottleCause::Power), // after the week
        ];
        let mut ssd = unavailable(LifeSubject::Ssd, "Samsung", "x");
        ssd.outcome = LifeOutcome::Remaining {
            low_days: 100.0,
            mid_days: 200.0,
            high_days: 300.0,
        };
        ssd.headline = "About 7 months of writes left".into();
        ssd.confidence = Confidence::Medium;
        let mut bat = unavailable(LifeSubject::Battery, "Battery", "x");
        bat.outcome = LifeOutcome::AlreadyPastLimit;
        bat.headline = "Time to think about a new battery".into();
        let none = unavailable(LifeSubject::Ssd, "Other", "unreadable");
        let lines = hardware_lines(&eps, from, to, &[ssd, bat, none]);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[0].contains("40 min") && lines[0].contains("30 min of heat") && lines[0].contains("10 min of power limit"),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].starts_with("Samsung: about 7 months") && lines[1].contains("confidence medium"),
            "{}",
            lines[1]
        );
        assert_eq!(lines[2], "Battery: Time to think about a new battery");
        assert!(hardware_lines(&[], from, to, &[]).is_empty());
        assert!(hardware_lines(&[ep(0, Some(0), ThrottleCause::Power)], from, to, &[]).is_empty());

        let mut i = input(&[]);
        i.hardware = lines.clone();
        i.crashes = seen(1);
        let r = weekly(i);
        assert!(r.highlights.iter().any(|h| h.starts_with("The CPU ran slower")));
        assert!(to_markdown(&r, UTC).contains("## Hardware\n\n- The CPU ran slower"));
        assert!(to_html(&r, UTC).contains("<h2>Hardware</h2>"));
        assert!(!to_markdown(&weekly(input(&[])), UTC).contains("## Hardware"));
    }
}
