//! Boot analysis: how long start-up took, what slowed it, and whether it is slower than usual. The stored boots (the
//! `boots` table) give the history; per-OS sources add the breakdown: `systemd-analyze time`/`blame` (Linux) and the
//! Diagnostics-Performance events 100-110 (Windows, `wevtutil ... /f:xml`). macOS keeps no breakdown, only the boot time
//! (`sysctl kern.boottime`), and says so.

use super::{clean, clip};
use crate::metrics::not_understood;
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Most steps listed.
pub const MAX_STEPS: usize = 15;

/// One thing that took time during start-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootStep {
    /// The service, driver or program.
    pub name: String,
    /// Seconds it took (or delayed start-up by).
    pub secs: f32,
}

/// One boot in the history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootRow {
    /// When the computer started.
    pub at: Timestamp,
    /// Seconds until the system was up, when known.
    pub boot_secs: Option<f32>,
    /// Seconds until it was ready for use (settled). `None`: as in [`crate::protocol::BootRecord::ready_secs`].
    pub ready_secs: Option<f32>,
}

impl BootRow {
    /// How long it took: until the computer was ready for use, else until the system was up.
    pub fn secs(&self) -> Option<f32> {
        self.ready_secs.or(self.boot_secs)
    }
}

/// The Boot view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BootReport {
    /// Boots, newest first.
    pub boots: Vec<BootRow>,
    /// What slowed the last start-up, slowest first.
    pub slowest: Vec<BootStep>,
    /// The start-up that `slowest` belongs to, as the OS measured it. It need not be among `boots`: Dyno records only one that it saw.
    pub system: Option<SystemBoot>,
    /// How the last recorded boot compares with the usual one, or `None` without enough history.
    pub verdict: Option<Compared>,
    /// Why the breakdown is unavailable (the history may still be there).
    pub steps_unavailable: Option<String>,
}

/// A start-up as the operating system measured it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemBoot {
    /// When it began, as its own record says. `None`: the start-up since which the computer runs.
    pub at: Option<Timestamp>,
    /// Seconds, when the system wrote them.
    pub secs: Option<f32>,
    /// What these seconds end with.
    pub until: Until,
}

/// Where a system stops its clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Until {
    /// All services have been started (`systemd-analyze time`).
    Services,
    /// The desktop is there and the computer is idle again (Windows). Microsoft explains the two parts for its Assessment Toolkit, "Main Path
    /// Boot" and "Post On/Off":
    /// <https://learn.microsoft.com/en-us/windows-hardware/test/wpt/optimizing-performance-and-responsiveness-exercise-1>. That `BootTime`
    /// of event 100 is the two together is our conclusion, from the names `MainPathBootTime` and `BootPostBootTime` and from their sum in
    /// published events (read 31 December 2026). Microsoft doesn't describe the fields of the event.
    Idle,
}

/// The last recorded start-up beside the usual one.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compared {
    /// The median of the earlier ones, in seconds.
    pub usual_secs: f32,
    /// What the last one is beside it.
    pub is: Than,
}

/// Slower, faster or neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Than {
    /// At least half as long again.
    Slower {
        /// So many percent.
        percent: u32,
    },
    /// A quarter shorter, or more.
    Faster,
    /// Neither.
    Usual,
}

/// Finds when the desktop settled after login: the first moment the machine stayed under a CPU threshold for a whole
/// hold time. Fed one sample at a time by the agent.
#[derive(Debug, Clone, Copy)]
pub struct SettleTracker {
    started: Timestamp,
    threshold: f32,
    hold_ms: i64,
    quiet_since: Option<Timestamp>,
}

impl SettleTracker {
    /// Starts watching at `started` (the moment the session began).
    pub fn new(started: Timestamp, threshold_percent: f32, hold_ms: i64) -> SettleTracker {
        SettleTracker {
            started,
            threshold: threshold_percent,
            hold_ms,
            quiet_since: None,
        }
    }

    /// A sample of the machine's CPU (percent) at `at`. Returns the seconds from the start to the beginning of the quiet
    /// stretch once that stretch has lasted the hold time.
    pub fn observe(&mut self, at: Timestamp, cpu_percent: f32) -> Option<f32> {
        if cpu_percent > self.threshold {
            self.quiet_since = None;
            return None;
        }
        let since = *self.quiet_since.get_or_insert(at);
        (at.since(since) >= self.hold_ms).then(|| since.since(self.started).max(0) as f32 / 1000.0)
    }
}

/// `Startup finished in 3.2s (firmware) + 5.1s (loader) + 2.3s (kernel) + 1min 12.5s (userspace) = 1min 23.1s`:
/// the total in seconds. In a container the total is missing, and `userspace` is all there is.
///
/// # Errors
/// It is not that sentence. Before the start-up is finished the tool fails instead.
pub fn parse_systemd_time(text: &str) -> Result<f32, String> {
    systemd_time(text).ok_or_else(|| not_understood("systemd-analyze"))
}

fn systemd_time(text: &str) -> Option<f32> {
    let line = text.lines().find(|l| l.starts_with("Startup finished in"))?;
    let total = match line.rsplit_once('=') {
        Some((_, total)) => total,
        None => line.strip_prefix("Startup finished in")?.split('(').next()?,
    };
    parse_systemd_duration(total.trim().trim_end_matches('.'))
}

/// `1min 12.5s`, `3.2s`, `450ms`, `2h 3min 4s`.
///
/// `None`: it is not a duration, or it has a unit that is not known here.
pub fn parse_systemd_duration(text: &str) -> Option<f32> {
    let mut secs = 0.0f32;
    let mut seen = false;
    for tok in text.split_whitespace() {
        let split = tok.find(|c: char| c.is_ascii_alphabetic())?;
        let (num, unit) = tok.split_at(split);
        let n: f32 = num.parse().ok()?;
        secs += match unit {
            "h" => n * 3600.0,
            "min" => n * 60.0,
            "s" => n,
            "ms" => n / 1000.0,
            "us" => n / 1_000_000.0,
            _ => return None,
        };
        seen = true;
    }
    seen.then_some(secs)
}

/// `systemd-analyze blame`: `1min 2.1s NetworkManager-wait-online.service` per line, slowest first.
///
/// # Errors
/// It says something, and no line is one.
pub fn parse_systemd_blame(text: &str) -> Result<Vec<BootStep>, String> {
    let mut out: Vec<BootStep> = text
        .lines()
        .map(clean)
        .filter_map(|l| {
            let (dur, name) = l.rsplit_once(' ')?;
            Some(BootStep {
                name: clip(name, 100),
                secs: parse_systemd_duration(dur)?,
            })
        })
        .collect();
    if out.is_empty() && !text.trim().is_empty() {
        return Err(not_understood("systemd-analyze"));
    }
    out.sort_by(|a, b| b.secs.total_cmp(&a.secs));
    out.truncate(MAX_STEPS);
    Ok(out)
}

/// One `<Event>` as `wevtutil qe ... /f:xml` prints it: its id, when it was written and its `Name`d data.
struct XmlEvent<'a> {
    id: u32,
    written: Option<&'a str>,
    data: Vec<(&'a str, &'a str)>,
}

/// Refuses a text that says something without an event in it. An empty one is an answer: the log has no such event.
fn refuse_without_events(xml: &str) -> Result<(), String> {
    let empty = xml.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').is_empty();
    if empty || !xml_events(xml).is_empty() {
        return Ok(());
    }
    Err(not_understood("wevtutil"))
}

/// Empty is an answer: whoever asks tells a text without events from an empty one ([`refuse_without_events`]).
fn xml_events(xml: &str) -> Vec<XmlEvent<'_>> {
    let mut out = Vec::new();
    for block in xml.split("<Event ").skip(1).take(64) {
        let block = block.split("</Event>").next().unwrap_or(block);
        let id = block
            .split("<EventID")
            .nth(1)
            .and_then(|r| r.split_once('>'))
            .and_then(|(_, r)| r.split('<').next())
            .and_then(|n| n.trim().parse().ok());
        let Some(id) = id else { continue };
        let written = block
            .split_once("SystemTime='")
            .and_then(|(_, r)| r.split_once('\''))
            .map(|(at, _)| at);
        let mut data = Vec::new();
        for part in block.split("<Data Name='").skip(1) {
            let Some((name, rest)) = part.split_once("'>") else { continue };
            let value = rest.split("</Data>").next().unwrap_or("");
            data.push((name, value));
        }
        out.push(XmlEvent { id, written, data });
    }
    out
}

fn data<'a>(e: &XmlEvent<'a>, name: &str) -> Option<&'a str> {
    e.data.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
}

/// What Windows wrote about its start-ups.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowsBoots {
    /// The newest one, and what slowed it, slowest first.
    pub newest: Option<(SystemBoot, Vec<BootStep>)>,
    /// So many events say no time that can be read. Nobody knows which start-up they are from.
    pub undated: usize,
}

/// The newest start-up in the events 100 to 110. Event 100 holds its length (`BootTime`) and its beginning (`BootStartTime`). Each of 101 to
/// 110 names one thing that slowed a start-up (`Name` or `FriendlyName`, `TotalTime` or `DegradationTime`) and repeats the beginning of that
/// start-up (`StartTime`). So they are put together by what they say themselves. When they were written says nothing, and neither does
/// the time since which the computer runs: with Fast Startup that can be weeks.
///
/// That the two beginnings are equal is our conclusion, Microsoft doesn't describe it. Published events of one Windows 10 computer show it
/// to the last digit: <https://forums.tomshardware.com/threads/how-to-debug-remedy-very-slow-w10-boot-blackscreen.2473143> (read
/// 31 December 2026). Where it isn't so, a length or a name is missing, and nothing stands with the wrong start-up.
///
/// `time` reads a time as Windows writes it, "2026-12-31T07:00:00.1234567Z".
///
/// # Errors
/// It says something, and there is no event in it.
pub fn parse_windows_boots(xml: &str, time: impl Fn(&str) -> Option<Timestamp>) -> Result<WindowsBoots, String> {
    refuse_without_events(xml)?;
    let began = |e: &XmlEvent<'_>| time(data(e, if e.id == 100 { "BootStartTime" } else { "StartTime" })?);
    let seconds = |e: &XmlEvent<'_>, name| data(e, name).and_then(|v| v.parse::<f32>().ok()).map(|ms| ms / 1000.0);
    let events: Vec<_> = xml_events(xml).into_iter().filter(|e| (100..=110).contains(&e.id)).collect();
    let undated = events.iter().filter(|e| began(e).is_none()).count();
    let Some(newest) = events.iter().filter_map(began).max() else {
        return Ok(WindowsBoots { newest: None, undated });
    };
    let (mut secs, mut steps) = (None, Vec::new());
    for e in events.iter().filter(|e| began(e) == Some(newest)) {
        if e.id == 100 {
            secs = seconds(e, "BootTime");
        } else if let (Some(name), Some(secs)) = (
            [data(e, "FriendlyName"), data(e, "Name")]
                .into_iter()
                .flatten()
                .find(|n| !n.is_empty()),
            seconds(e, "TotalTime").or_else(|| seconds(e, "DegradationTime")),
        ) {
            steps.push(BootStep {
                name: clip(name, 100),
                secs,
            });
        }
    }
    steps.sort_by(|a, b| b.secs.total_cmp(&a.secs));
    steps.truncate(MAX_STEPS);
    let boot = SystemBoot {
        at: Some(newest),
        secs,
        until: Until::Idle,
    };
    Ok(WindowsBoots {
        newest: Some((boot, steps)),
        undated,
    })
}

/// When Windows was switched on or restarted last, from the events 27 of `Microsoft-Windows-Kernel-Boot`, the newest first. Nothing: the
/// log holds no start. An error: the newest event can't be read, so an older one may not be the last start.
///
/// The counter of the time since the start goes on over a shutdown with Fast Startup, which is on by default: Windows then hibernates its
/// kernel (<https://learn.microsoft.com/en-us/troubleshoot/windows-client/setup-upgrade-and-drivers/fast-startup-causes-system-hibernation-shutdown-fail>).
/// `BootType` is 0 after a full shutdown or a restart, 1 after a shutdown with Fast Startup, and 2 after hibernation, which is no start.
/// Microsoft doesn't describe the event; guides agree on these numbers
/// (<https://www.elevenforum.com/t/check-if-last-boot-was-from-fast-startup-hibernate-restart-or-shutdown-in-windows-11.45563>), and one
/// report says that some Windows 11 leaves it out after Fast Startup (<https://learn.microsoft.com/en-us/answers/questions/635753/>). All
/// read 31 December 2026. Whoever asks takes the counter's time then, which is right or too early, never too late.
pub fn parse_windows_starts(xml: &str, time: impl Fn(&str) -> Option<Timestamp>) -> Result<Option<Timestamp>, String> {
    refuse_without_events(xml)?;
    for e in xml_events(xml).iter().filter(|e| e.id == 27) {
        let kind = data(e, "BootType").unwrap_or_default();
        match kind.trim_start_matches("0x") {
            "2" => {}
            "0" | "1" => {
                let at = e.written.and_then(&time);
                return at
                    .map(Some)
                    .ok_or_else(|| "The time of the last start in Windows' log can't be read.".into());
            }
            _ => {
                return Err(format!(
                    "Dyno doesn't know the kind of start \"{}\" in Windows' log.",
                    clip(kind, 20)
                ))
            }
        }
    }
    Ok(None)
}

/// `kern.boottime: { sec = 1792628306, usec = 91888 } Thu Oct 22 08:18:26 2026`: when the computer started.
///
/// `None`: there is no such time in it.
pub fn parse_macos_boottime(text: &str) -> Option<Timestamp> {
    let sec = text.split("sec =").nth(1)?.split(',').next()?.trim().parse::<i64>().ok()?;
    (sec > 0).then_some(Timestamp(sec.checked_mul(1000)?))
}

/// How the last recorded boot compares with the median of the earlier ones. Needs at least three earlier boots with a time.
pub fn verdict(boots: &[BootRow]) -> Option<Compared> {
    let mut sorted: Vec<&BootRow> = boots.iter().collect();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.at));
    let (last, earlier) = sorted.split_first()?;
    let last_secs = last.secs()?;
    let mut prev: Vec<f32> = earlier.iter().filter_map(|b| b.secs()).collect();
    if prev.len() < 3 {
        return None;
    }
    prev.sort_by(f32::total_cmp);
    let median = prev[prev.len() / 2];
    if median <= 0.0 {
        return None;
    }
    let ratio = last_secs / median;
    Some(Compared {
        usual_secs: median,
        is: if ratio >= 1.5 {
            Than::Slower {
                percent: ((ratio - 1.0) * 100.0).round() as u32,
            }
        } else if ratio <= 0.75 {
            Than::Faster
        } else {
            Than::Usual
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_of_windows_is_told_from_the_end_of_hibernation() {
        let event = |kind: &str, at: &str| {
            format!(
                "<Event xmlns='x'><System><EventID>27</EventID><TimeCreated SystemTime='{at}'/></System><EventData>\
                 <Data Name='BootType'>{kind}</Data></EventData></Event>\n"
            )
        };
        let of = |xml: String| parse_windows_starts(&xml, |at| at.parse().ok().map(Timestamp));
        assert_eq!(of(String::new()), Ok(None));
        assert!(of("Access is denied.".into()).is_err(), "that is no log without a start");
        assert_eq!(of(event("2", "9") + &event("0x2", "8")), Ok(None), "it only woke up");
        assert_eq!(
            of(event("0x2", "9") + &event("0x1", "7") + &event("0", "5")),
            Ok(Some(Timestamp(7)))
        );
        assert_eq!(of(event("0", "9") + &event("1", "7")), Ok(Some(Timestamp(9))));
        // An older start is not taken for the last one.
        assert!(of(event("1", "soon") + &event("0", "5")).is_err());
        assert!(of(event("7", "9") + &event("0", "5")).unwrap_err().contains("\"7\""));
    }

    #[test]
    fn systemd_durations() {
        assert_eq!(parse_systemd_duration("3.2s"), Some(3.2));
        assert_eq!(parse_systemd_duration("1min 12.5s"), Some(72.5));
        assert_eq!(parse_systemd_duration("450ms"), Some(0.45));
        assert_eq!(parse_systemd_duration("2h 3min 4s"), Some(7384.0));
        assert_eq!(parse_systemd_duration("soon"), None);
        assert_eq!(parse_systemd_duration(""), None);
        assert_eq!(parse_systemd_duration("5 parsecs"), None);
    }

    #[test]
    fn systemd_time_and_blame() {
        let t = "Startup finished in 3.2s (firmware) + 5.1s (loader) + 2.3s (kernel) + 1min 12.5s (userspace) = 1min 23.1s\ngraphical.target reached after 1min 12s in userspace.";
        assert!((parse_systemd_time(t).unwrap() - 83.1).abs() < 0.01);
        assert_eq!(
            parse_systemd_time("Startup finished in 2.5s (userspace) \n"),
            Ok(2.5),
            "a container"
        );
        for unread in ["nothing", "", "Startup finished in a while = soon"] {
            assert!(parse_systemd_time(unread).is_err(), "{unread}");
        }
        assert_eq!(parse_systemd_blame("\n"), Ok(vec![]), "nothing took time");
        assert!(parse_systemd_blame("junk\nmore junk\n").is_err());
        let b =
            parse_systemd_blame("1.2s plymouth.service\n1min 2.1s NetworkManager-wait-online.service\n\n300ms x.service\njunk\n").unwrap();
        assert_eq!(b[0].name, "NetworkManager-wait-online.service");
        assert!((b[0].secs - 62.1).abs() < 0.01);
        assert_eq!(b.len(), 3);
    }

    const BEGAN: &str = "2015-10-26T17:21:20.785438400Z";
    const DAY_BEFORE: &str = "2015-10-25T17:21:20.785438400Z";

    /// The program reads times with a calendar; here there are only these two.
    fn time(text: &str) -> Option<Timestamp> {
        match text {
            BEGAN => Some(Timestamp(1_445_880_080_785)),
            DAY_BEFORE => Some(Timestamp(1_445_793_680_785)),
            _ => None,
        }
    }

    fn event(id: u32, data: &[(&str, &str)]) -> String {
        let data: String = data
            .iter()
            .map(|(name, value)| format!("<Data Name='{name}'>{value}</Data>"))
            .collect();
        format!("<Event xmlns='x'><System><EventID>{id}</EventID></System><EventData>{data}</EventData></Event>\n")
    }

    fn whole(began: &str, millis: &str) -> String {
        event(
            100,
            &[("BootStartTime", began), ("BootTime", millis), ("MainPathBootTime", "41504")],
        )
    }

    fn slowed(began: &str, name: &str, millis: &str) -> String {
        event(
            101,
            &[("StartTime", began), ("Name", name), ("FriendlyName", ""), ("TotalTime", millis)],
        )
    }

    /// Its length, what slowed it, and how many events were left out.
    fn read(xml: &str) -> (Option<Option<f32>>, Vec<String>, usize) {
        let boots = parse_windows_boots(xml, time).unwrap();
        let names = |steps: &[BootStep]| steps.iter().map(|s| s.name.clone()).collect();
        let (secs, steps) = boots
            .newest
            .map_or((None, Vec::new()), |(boot, steps)| (Some(boot.secs), names(&steps)));
        (secs, steps, boots.undated)
    }

    /// With Fast Startup the computer runs since weeks for the system's own clock, and yesterday's programs stand in the log beside those of
    /// today (401, 404).
    #[test]
    fn only_the_newest_start_up_of_the_log_of_windows_counts() {
        let two = slowed(BEGAN, "small", "300") + &slowed(BEGAN, "big", "9100") + &whole(BEGAN, "67404");
        let old = slowed(DAY_BEFORE, "gone", "20000") + &whole(DAY_BEFORE, "90000");
        for log in [two.clone() + &old, old.clone() + &two] {
            assert_eq!(
                read(&log),
                (Some(Some(67.404)), vec!["big".into(), "small".into()], 0),
                "in either order"
            );
        }
        let at = parse_windows_boots(&two, time).unwrap().newest.unwrap().0.at.unwrap();
        assert_eq!(at, Timestamp(1_445_880_080_785));

        assert_eq!(
            read(&(slowed(BEGAN, "big", "1") + &old)),
            (Some(None), vec!["big".into()], 0),
            "no length is not yesterday's"
        );
        assert_eq!(
            read(&(whole(BEGAN, "67404") + &old)),
            (Some(Some(67.404)), vec![], 0),
            "nothing slowed the newest"
        );
    }

    #[test]
    fn an_event_that_does_not_say_its_start_up_is_counted_and_left_out() {
        let without = event(101, &[("Name", "odd"), ("TotalTime", "9000")]);
        let both = without + &slowed("soon", "odd", "9000");
        assert_eq!(read(&(both.clone() + &whole(BEGAN, "67404"))), (Some(Some(67.404)), vec![], 2));
        assert_eq!(read(&both), (None, vec![], 2));
        assert_eq!(read(&whole("", "67404")), (None, vec![], 1));
    }

    #[test]
    fn a_log_without_start_ups_has_none() {
        let other = event(200, &[("StartTime", BEGAN), ("Name", "other"), ("TotalTime", "1")]);
        for log in ["", "\u{feff}\r\n", &other] {
            assert_eq!(parse_windows_boots(log, time), Ok(WindowsBoots::default()), "{log}");
        }
        for unread in ["garbage", "garbage <Event ", "<Event ></Event>"] {
            assert!(parse_windows_boots(unread, time).is_err(), "{unread}");
        }
        let friendly = event(
            103,
            &[
                ("StartTime", BEGAN),
                ("Name", "svc.exe"),
                ("FriendlyName", "Service"),
                ("DegradationTime", "5"),
            ],
        );
        assert_eq!(read(&friendly), (Some(None), vec!["Service".into()], 0));
        assert_eq!(
            read(&whole(BEGAN, "long")),
            (Some(None), vec![], 0),
            "a length that is no number is not known"
        );
    }

    #[test]
    fn macos_boot_time() {
        let t = parse_macos_boottime("kern.boottime: { sec = 1792628306, usec = 91888 } Thu Oct 22 08:18:26 2026").unwrap();
        assert_eq!(t, Timestamp(1_792_628_306_000));
        assert_eq!(parse_macos_boottime("nope"), None);
        assert_eq!(parse_macos_boottime("sec = -1,"), None);
    }

    fn boot(at: i64, ready: Option<f32>) -> BootRow {
        BootRow {
            at: Timestamp(at),
            boot_secs: None,
            ready_secs: ready,
        }
    }

    #[test]
    fn the_desktop_settles_when_the_cpu_stays_quiet_for_the_hold_time() {
        let mut t = SettleTracker::new(Timestamp(0), 30.0, 30_000);
        assert_eq!(t.observe(Timestamp(10_000), 80.0), None);
        assert_eq!(t.observe(Timestamp(20_000), 10.0), None);
        // A spike resets the quiet stretch.
        assert_eq!(t.observe(Timestamp(30_000), 60.0), None);
        assert_eq!(t.observe(Timestamp(40_000), 5.0), None);
        assert_eq!(t.observe(Timestamp(60_000), 5.0), None);
        assert_eq!(t.observe(Timestamp(70_000), 5.0), Some(40.0));
        // A start in the future never gives a negative time.
        let mut f = SettleTracker::new(Timestamp(100_000), 30.0, 0);
        assert_eq!(f.observe(Timestamp(10), 1.0), Some(0.0));
    }

    #[test]
    fn the_verdict_compares_with_the_median() {
        let usual = [boot(1, Some(40.0)), boot(2, Some(42.0)), boot(3, Some(44.0)), boot(4, Some(41.0))];
        let with = |secs| {
            let mut all = usual.to_vec();
            all.push(boot(5, Some(secs)));
            verdict(&all).map(|compared| (compared.usual_secs, compared.is))
        };
        assert_eq!(with(90.0), Some((42.0, Than::Slower { percent: 114 })));
        assert_eq!(with(43.0), Some((42.0, Than::Usual)));
        assert_eq!(with(20.0), Some((42.0, Than::Faster)));
        assert_eq!(verdict(&usual[..3]), None);
        assert_eq!(verdict(&[]), None);
        assert_eq!(
            verdict(&[boot(9, None), boot(1, Some(1.0)), boot(2, Some(1.0)), boot(3, Some(1.0))]),
            None
        );
    }
}
