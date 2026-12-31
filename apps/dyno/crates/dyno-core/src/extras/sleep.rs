//! "Why won't it sleep?" and "what woke it?": parsers for `pmset -g assertions` and `pmset -g log` (macOS),
//! `powercfg /requests` and `powercfg /lastwake` (Windows) and `systemd-inhibit --list` (Linux). Read only; the agent
//! runs the tools and shows what these functions return.

use super::{clean, clip};
use crate::helper_extras::{Requester, WakeRequest};
use crate::issues::parse_timestamp;
use crate::metrics::Reading;
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Most entries of each list.
pub const MAX_ENTRIES: usize = 50;

/// What a blocker prevents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Prevents {
    /// The computer going to sleep when idle.
    Sleep,
    /// The display turning off.
    DisplaySleep,
    /// Something else (a network, a shutdown, a lid switch).
    Other,
}

/// Something that keeps the computer awake.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepBlocker {
    /// The program, service or driver.
    pub name: String,
    /// Its process, when the tool says.
    pub pid: Option<u32>,
    /// What it prevents.
    pub prevents: Prevents,
    /// Why, in the program's words (clipped).
    pub reason: String,
    /// How long it has held on, when the tool says ("00:12:03").
    pub held_for: Option<String>,
}

/// One wake of the computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeEvent {
    /// When. Windows does not say it.
    pub at: Option<Timestamp>,
    /// What woke it.
    pub reason: String,
}

/// The wakes that a system's record holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WakeLog {
    /// The wakes, newest first.
    pub events: Vec<WakeEvent>,
    /// The time from which on every wake is among them. `None`: the record holds only the last wake.
    pub since: Option<Timestamp>,
}

/// The "Sleep" view: blockers and recent wakes, each possibly unavailable with a reason.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SleepReport {
    /// When Dyno looked: up to then the wakes go.
    pub at: Timestamp,
    /// What keeps the computer awake now.
    pub blockers: Vec<SleepBlocker>,
    /// Recent wakes.
    pub wakes: Reading<WakeLog>,
    /// Why the blockers could not be read.
    pub blockers_unavailable: Option<String>,
    /// Who read the blockers.
    #[serde(default)]
    pub blockers_via: crate::read_via::ReadVia,
}

impl SleepReport {
    /// A report of that time in which nothing was read yet.
    pub fn at(at: Timestamp) -> SleepReport {
        SleepReport {
            at,
            blockers: Vec::new(),
            wakes: Reading::unavailable("The wakes were not read."),
            blockers_unavailable: None,
            blockers_via: crate::read_via::ReadVia::Local,
        }
    }
}

fn prevents_from(kind: &str) -> Prevents {
    let k = kind.to_ascii_lowercase();
    if k.contains("display") {
        Prevents::DisplaySleep
    } else if k.contains("sleep") || k.contains("idle") {
        Prevents::Sleep
    } else {
        Prevents::Other
    }
}

/// `pmset -g assertions`: the lines under "Listed by owning process", e.g.
/// `pid 123(coreaudiod): [0x0000000100019f7a] 00:12:03 PreventUserIdleSystemSleep named: "audio playing"`.
/// Assertions that do not prevent sleep (BackgroundTask, UserIsActive...) are dropped.
pub fn parse_pmset_assertions(text: &str) -> Vec<SleepBlocker> {
    let mut out = Vec::new();
    for line in text.lines().map(clean) {
        let Some(rest) = line.strip_prefix("pid ") else { continue };
        let Some((pid_name, tail)) = rest.split_once("): ") else { continue };
        let Some((pid, name)) = pid_name.split_once('(') else { continue };
        let Ok(pid) = pid.trim().parse::<u32>() else { continue };
        let mut parts = tail.splitn(4, ' ');
        let (Some(_id), Some(held), Some(kind), Some(rest)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if !kind.starts_with("Prevent") || !kind.contains("Sleep") {
            continue;
        }
        let prevents = prevents_from(kind);
        let reason = rest
            .split_once("named:")
            .map(|(_, r)| r.trim().trim_matches('"').to_string())
            .unwrap_or_default();
        if out.len() >= MAX_ENTRIES {
            break;
        }
        out.push(SleepBlocker {
            name: clip(name, 100),
            pid: Some(pid),
            prevents,
            reason: clip(&reason, 200),
            held_for: held.contains(':').then(|| held.to_string()),
        });
    }
    out
}

/// `pmset -g log`: lines such as `2026-10-23 08:01:12 +0800 Wake  Wake from Normal Sleep [CDNVA] : due to EC.LidOpen/Lid Open`.
/// A text without one line of this form is not understood.
pub fn parse_pmset_wakes(text: &str) -> Result<WakeLog, String> {
    let mut since = None;
    let mut events = Vec::new();
    for line in text.lines().map(clean) {
        let Some((stamp, rest)) = line.split_at_checked(25) else { continue };
        // A line without a time is a heading or goes on from the one before.
        let Some(at) = parse_timestamp(stamp) else { continue };
        since = since.or(Some(at));
        let kind = rest.trim_start();
        // The "Wake Requests" summary lines have no cause; real wakes say "due to".
        if let (true, Some((_, reason))) = (
            kind.starts_with("Wake ") || kind.starts_with("DarkWake "),
            rest.split_once("due to"),
        ) {
            events.push(WakeEvent {
                at: Some(at),
                reason: clip(reason.trim(), 200),
            });
        }
    }
    if since.is_none() {
        return Err("Dyno does not understand what the system's log says.".into());
    }
    events.reverse();
    if events.len() > MAX_ENTRIES {
        events.truncate(MAX_ENTRIES);
        since = events.last().and_then(|oldest| oldest.at);
    }
    Ok(WakeLog { events, since })
}

/// The sleep blockers `powercfg /requests` listed. The text is read once, by [`crate::helper_extras::parse_requests`] (the
/// helper's parser and the agent's own run of the tool share it, rule 55); this turns its requests into the report's blockers.
pub fn blockers_from_requests(requests: &[WakeRequest]) -> Vec<SleepBlocker> {
    requests
        .iter()
        .take(MAX_ENTRIES)
        .map(|r| {
            let prevents = match r.category.as_str() {
                "DISPLAY" => Prevents::DisplaySleep,
                "SYSTEM" | "AWAYMODE" => Prevents::Sleep,
                _ => Prevents::Other,
            };
            let short = r.name.rsplit(['\\', '/']).next().unwrap_or(&r.name);
            let kind = match r.requester {
                Requester::Process => "process",
                Requester::Driver => "driver",
                Requester::Service => "service",
                Requester::Other => "other",
            };
            SleepBlocker {
                name: clip(short, 100),
                pid: None,
                prevents,
                reason: match &r.reason {
                    Some(why) => clip(why, 200),
                    None => format!("{kind} request ({})", r.category.to_ascii_lowercase()),
                },
                held_for: None,
            }
        })
        .collect()
}

/// `powercfg /lastwake`: `Wake History Count - 1`, then `Wake Source [0]` blocks with `Type:` and `Friendly Name:`. A text without a
/// source that does not say "0" is not understood: Windows writes it in its own language.
pub fn parse_powercfg_lastwake(text: &str) -> Result<WakeLog, String> {
    let mut out = Vec::new();
    let (mut kind, mut name): (Option<String>, Option<String>) = (None, None);
    let flush = |kind: &mut Option<String>, name: &mut Option<String>, out: &mut Vec<WakeEvent>| {
        let reason = match (kind.take(), name.take()) {
            (Some(k), Some(n)) => format!("{k}: {n}"),
            (Some(k), None) => k,
            (None, Some(n)) => n,
            (None, None) => return,
        };
        out.push(WakeEvent { at: None, reason });
    };
    for line in text.lines().map(clean) {
        if line.starts_with("Wake Source [") {
            flush(&mut kind, &mut name, &mut out);
        } else if let Some(v) = line.strip_prefix("Type:") {
            kind = Some(clip(v.trim(), 100));
        } else if let Some(v) = line.strip_prefix("Friendly Name:") {
            name = Some(clip(v.trim(), 200));
        } else if let Some(v) = line.strip_prefix("Instance Path:") {
            // Used only when there is no friendly name.
            if name.is_none() {
                name = Some(clip(v.trim(), 200));
            }
        }
    }
    flush(&mut kind, &mut name, &mut out);
    out.truncate(MAX_ENTRIES);
    if out.is_empty() && !text.lines().any(|line| line.trim_end().ends_with("- 0")) {
        return Err("Dyno does not understand what powercfg says about the last wake.".into());
    }
    Ok(WakeLog { events: out, since: None })
}

/// `systemd-inhibit --list`: a table `WHO UID USER PID COMM WHAT WHY MODE`. `WHO` and `WHY` may hold spaces, so the row is
/// anchored on the numeric `UID` and `PID` columns. Only `block` inhibitors that mention sleep or idle count.
pub fn parse_systemd_inhibit(text: &str) -> Vec<SleepBlocker> {
    let mut out = Vec::new();
    for line in text.lines().skip(1).map(clean) {
        let t: Vec<&str> = line.split_whitespace().collect();
        let num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let Some(uid) = (1..t.len().saturating_sub(5)).find(|&i| num(t[i]) && num(t[i + 2])) else {
            continue;
        };
        let (who, pid, what) = (t[..uid].join(" "), t[uid + 2], t[uid + 4]);
        let mode = t[t.len() - 1];
        let why = t[uid + 5..t.len() - 1].join(" ");
        if mode != "block" {
            continue;
        }
        let prevents = if what.contains("sleep") {
            Prevents::Sleep
        } else if what.contains("idle") {
            Prevents::DisplaySleep
        } else {
            continue;
        };
        if out.len() < MAX_ENTRIES {
            out.push(SleepBlocker {
                name: clip(&who, 100),
                pid: pid.parse().ok(),
                prevents,
                reason: clip(&why, 200),
                held_for: None,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSERTIONS: &str = "2026-10-23 10:15:01 +0800
Assertion status system-wide:
   BackgroundTask                 0
   UserIsActive                   1
   PreventUserIdleDisplaySleep    1
   PreventSystemSleep             0
   PreventUserIdleSystemSleep     1
Listed by owning process:
   pid 412(coreaudiod): [0x0000000100019f7a] 00:12:03 PreventUserIdleSystemSleep named: \"com.apple.audio.context412.preventuseridlesleep\"
\tCreated for PID: 801.
   pid 977(Zoom): [0x000000010001abcd] 01:02:03 PreventUserIdleDisplaySleep named: \"Zoom meeting\"
   pid 55(backupd): [0x0000000100011111] 00:00:12 BackgroundTask named: \"com.apple.backupd\"
Kernel Assertions: 0x4=USB
";

    #[test]
    fn pmset_assertions_keep_only_what_prevents_sleep() {
        let b = parse_pmset_assertions(ASSERTIONS);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].name, "coreaudiod");
        assert_eq!(b[0].pid, Some(412));
        assert_eq!(b[0].prevents, Prevents::Sleep);
        assert_eq!(b[0].held_for.as_deref(), Some("00:12:03"));
        assert!(b[0].reason.contains("preventuseridlesleep"));
        assert_eq!(b[1].prevents, Prevents::DisplaySleep);
        assert_eq!(b[1].reason, "Zoom meeting");
    }

    #[test]
    fn pmset_wakes_are_newest_first_and_need_a_reason() {
        let log = "2026-10-22 23:01:00 +0800 Sleep   Entering Sleep state due to 'Idle Sleep':TCPKeepAlive=active
2026-10-23 08:01:12 +0800 Wake    Wake from Normal Sleep [CDNVA] : due to EC.LidOpen/Lid Open: Using AC
2026-10-23 03:00:00 +0800 DarkWake DarkWake from Normal Sleep [CDNPB] : due to RTC/Maintenance Using AC
2026-10-23 09:00:00 +0800 Wake Requests [Wake Requests]
garbage
";
        let at = |text: &str| parse_timestamp(text);
        let w = parse_pmset_wakes(log).unwrap();
        assert_eq!(w.since, at("2026-10-22T23:01:00+08:00"), "from the first line on");
        assert_eq!(w.events.len(), 2);
        assert_eq!(w.events[0].at, at("2026-10-23T03:00:00+08:00"));
        assert!(w.events[1].reason.starts_with("EC.LidOpen"));
        let quiet = parse_pmset_wakes("2026-10-22 23:01:00 +0800 Sleep   Entering Sleep\n").unwrap();
        assert_eq!(
            (quiet.events, quiet.since),
            (vec![], at("2026-10-22T23:01:00+08:00")),
            "no wake since then"
        );
        let long: String = (0..60)
            .map(|m| format!("2026-10-23 08:{m:02}:00 +0000 Wake    Wake [X] : due to RTC\n"))
            .collect();
        let long = parse_pmset_wakes(&long).unwrap();
        assert_eq!(long.events.len(), MAX_ENTRIES);
        assert_eq!(long.since, at("2026-10-23T08:10:00Z"), "what was cut off is not claimed");
        for odd in ["", "garbage\n"] {
            assert!(parse_pmset_wakes(odd).is_err(), "{odd:?}");
        }
    }

    #[test]
    fn powercfg_requests_per_section() {
        let t = "DISPLAY:
None.

SYSTEM:
[PROCESS] \\Device\\HarddiskVolume3\\Program Files\\App\\player.exe
Playing a video

[DRIVER] Realtek High Definition Audio

AWAYMODE:
None.
";
        let b = blockers_from_requests(&crate::helper_extras::parse_requests(t));
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].name, "player.exe");
        assert_eq!(b[0].prevents, Prevents::Sleep);
        assert_eq!(b[0].reason, "Playing a video");
        assert_eq!(b[1].name, "Realtek High Definition Audio");
        assert!(b[1].reason.contains("driver request (system)"));
        assert!(blockers_from_requests(&crate::helper_extras::parse_requests("DISPLAY:\nNone.\n")).is_empty());
    }

    #[test]
    fn powercfg_lastwake() {
        let t = "Wake History Count - 1
Wake History [0]
  Wake Source Count - 1
  Wake Source [0]
    Type: Device
    Instance Path: PCI\\VEN_8086&DEV_15F3\\4&1A2B3C
    Friendly Name: Intel(R) Ethernet Controller
";
        let w = parse_powercfg_lastwake(t).unwrap();
        assert_eq!((w.events.len(), w.since), (1, None));
        assert_eq!(w.events[0].reason, "Device: Intel(R) Ethernet Controller");
        assert_eq!(parse_powercfg_lastwake("Wake History Count - 0\r\n"), Ok(WakeLog::default()));
        assert!(parse_powercfg_lastwake("Anzahl - 1\r\nQuelle [0]\r\n").is_err(), "another language");
    }

    #[test]
    fn systemd_inhibitors_that_block_sleep() {
        let t = "WHO            UID  USER PID  COMM            WHAT                 WHY                       MODE
Firefox        1000 sam  2210 firefox        sleep                Playing audio             block
NetworkManager 0    root 800  NetworkManager  sleep                NetworkManager needs to turn off networks delay
GNOME Shell    1000 sam  1500 gnome-shell     handle-power-key     Handling keypress         block
3 inhibitors listed.
";
        let b = parse_systemd_inhibit(t);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].name, "Firefox");
        assert_eq!(b[0].pid, Some(2210));
        assert_eq!(b[0].reason, "Playing audio");
    }

    #[test]
    fn garbage_and_huge_lines_never_panic() {
        let junk = "pid (: \npid x(y): z\n\u{0}\n".to_string() + &"a".repeat(5_000);
        assert!(parse_pmset_assertions(&junk).is_empty());
        assert!(parse_pmset_wakes(&junk).is_err());
        assert!(blockers_from_requests(&crate::helper_extras::parse_requests(&junk)).is_empty());
        assert!(parse_systemd_inhibit(&junk).is_empty());
        assert!(parse_pmset_wakes("é".repeat(30).as_str()).is_err());
    }
}
