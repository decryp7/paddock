//! The OS readers behind the extras (WP-13). Every function runs read-only tools through a
//! [`ToolRunner`] (so tests script the answers) with a timeout, and hands their output to the pure parsers in
//! `dyno_core`. The OS is a parameter (`std::env::consts::OS` values), so every branch is tested on every host.
//! A tool that is missing, slow or refused becomes an "unavailable: reason" in the report, never an error.

use crate::runner::ToolRunner;
use dyno_core::extras::boot::{self, BootStep, SystemBoot, Until};
use dyno_core::extras::gpu::{self, GpuProcess, GpuReport};
use dyno_core::extras::sleep::{self, SleepReport};
use dyno_core::extras::software::{self, SoftwareInventory};
use dyno_core::extras::usage::{self, EnergySample};
use dyno_core::helper_extras::parse_requests;
use dyno_core::metrics::Reading;
use dyno_core::ports::PlatformError;
use dyno_core::process::ListOrReason;
use dyno_core::time::Timestamp;
use std::time::Duration;

/// How long a quick tool may take.
const QUICK: Duration = Duration::from_secs(10);
/// How long the slow ones (software lists, event logs) may take.
const SLOW: Duration = Duration::from_secs(45);

fn run(r: &dyn ToolRunner, program: &str, args: &[&str], timeout: Duration) -> Result<String, PlatformError> {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    r.run(program, &args, timeout)
}

/// Why a tool could not be read, as one sentence.
fn why(tool: &str, e: &PlatformError) -> String {
    match e {
        PlatformError::Unsupported(m)
        | PlatformError::AccessDenied(m)
        | PlatformError::Timeout(m)
        | PlatformError::Failed(m)
        | PlatformError::NotFound(m) => {
            if m.is_empty() {
                format!("{tool} could not be read.")
            } else {
                m.clone()
            }
        }
    }
}

/// What keeps this Windows computer awake, read with the caller's own rights (`powercfg /requests`; many Windows versions
/// refuse without administrator rights). The text is parsed by the one parser the helper uses too.
///
/// # Errors
/// The tool's refusal or failure.
pub fn windows_wake_requests(r: &dyn ToolRunner) -> Result<Vec<sleep::SleepBlocker>, PlatformError> {
    let text = run(r, "powercfg", &["/requests"], QUICK)?;
    let requests = parse_requests(&text).map_err(PlatformError::Failed)?;
    Ok(sleep::blockers_from_requests(&requests))
}

/// The sentence for a refused `powercfg /requests`.
pub fn windows_wake_refused(e: &PlatformError) -> String {
    format!(
        "Windows only lets an administrator list what keeps it awake ({}).",
        why("powercfg", e)
    )
}

/// Sleep blockers and the last wakes.
pub fn sleep_report(r: &dyn ToolRunner, os: &str, now: Timestamp) -> SleepReport {
    sleep_report_with(r, os, now, &mut || windows_wake_requests(r).map_err(|e| windows_wake_refused(&e)))
}

/// [`sleep_report`] where the caller reads what keeps a Windows computer awake (the agent asks the helper first). `windows` is
/// called only for `os == "windows"`; its `Err` is the sentence that the report gives.
pub fn sleep_report_with(
    r: &dyn ToolRunner,
    os: &str,
    now: Timestamp,
    windows: &mut dyn FnMut() -> Result<Vec<sleep::SleepBlocker>, String>,
) -> SleepReport {
    let mut report = SleepReport::at(now);
    report.blockers = blockers(r, os, windows);
    report.wakes = match os {
        "macos" => {
            let log = run(r, "/usr/bin/pmset", &["-g", "log"], SLOW).map_err(|e| why("pmset", &e));
            Reading::from_result(log.and_then(|t| sleep::parse_pmset_wakes(&t)))
        }
        "windows" => {
            let last = run(r, "powercfg", &["/lastwake"], QUICK).map_err(|e| why("powercfg", &e));
            Reading::from_result(last.and_then(|t| sleep::parse_powercfg_lastwake(&t)))
        }
        "linux" => Reading::unavailable(
            "Linux keeps no simple record of what woke the computer; check the journal (journalctl -b -t systemd-sleep).",
        ),
        _ => Reading::unavailable(NO_SLEEP_REPORT),
    };
    report
}

const NO_SLEEP_REPORT: &str = "This system has no sleep report Dyno can read.";

/// What keeps the computer awake now: the part of [`sleep_report`] that is quick. A Mac's log of its wakes takes seconds to read.
pub fn sleep_blockers(r: &dyn ToolRunner, os: &str) -> ListOrReason<sleep::SleepBlocker> {
    blockers(r, os, &mut || windows_wake_requests(r).map_err(|e| windows_wake_refused(&e)))
}

fn blockers(
    r: &dyn ToolRunner,
    os: &str,
    windows: &mut dyn FnMut() -> Result<Vec<sleep::SleepBlocker>, String>,
) -> ListOrReason<sleep::SleepBlocker> {
    let blockers = match os {
        "macos" => run(r, "/usr/bin/pmset", &["-g", "assertions"], QUICK)
            .map_err(|e| why("pmset", &e))
            .and_then(|t| sleep::parse_pmset_assertions(&t)),
        // `powercfg /requests` needs administrator rights on many Windows versions; say so instead of showing nothing.
        "windows" => windows(),
        "linux" => run(r, "systemd-inhibit", &["--list", "--no-pager"], QUICK)
            .map_err(|e| why("systemd-inhibit", &e))
            .and_then(|t| sleep::parse_systemd_inhibit(&t)),
        _ => Err(NO_SLEEP_REPORT.into()),
    };
    match blockers {
        Ok(mut items) => {
            let truncated = items.len() > sleep::MAX_ENTRIES;
            items.truncate(sleep::MAX_ENTRIES);
            ListOrReason::Items { items, truncated }
        }
        Err(why) => ListOrReason::Unavailable(why),
    }
}

/// What the OS says about a start-up: which one and how long (when it tells), what slowed it, and when the computer started (macOS, which
/// keeps no breakdown).
pub struct BootFacts {
    /// The start-up that the system wrote about last.
    pub system: Option<SystemBoot>,
    /// What slowed it.
    pub steps: Vec<BootStep>,
    /// When the computer started, when the OS tells.
    pub started_at: Option<Timestamp>,
    /// Why the breakdown is unavailable.
    pub unavailable: Option<String>,
}

/// A time in the log of Windows. One that can't be read is counted by whoever asks.
///
/// `None`: it is not a time.
fn windows_time(text: &str) -> Option<Timestamp> {
    // conformance: dropped-error — the page says how many could not be read
    let at = text.trim().parse::<jiff::Timestamp>().ok()?;
    Some(Timestamp(at.as_millisecond()))
}

/// When the computer was switched on or restarted last, as the system's log says it. Nothing: this system has no such log, or no start is in
/// it. Only Windows needs it ([`boot::parse_windows_starts`] says why).
pub fn logged_start(r: &dyn ToolRunner, os: &str) -> Result<Option<Timestamp>, String> {
    if os != "windows" {
        return Ok(None);
    }
    let args = [
        "qe",
        "System",
        "/q:*[System[Provider[@Name='Microsoft-Windows-Kernel-Boot'] and (EventID=27)]]",
        "/c:64",
        "/rd:true",
        "/f:xml",
    ];
    let log = run(r, "wevtutil", &args, SLOW).map_err(|e| why("wevtutil", &e))?;
    boot::parse_windows_starts(&log, windows_time)
}

/// Reads the boot facts.
pub fn boot_facts(r: &dyn ToolRunner, os: &str) -> BootFacts {
    let mut f = BootFacts {
        system: None,
        steps: Vec::new(),
        started_at: None,
        unavailable: None,
    };
    match os {
        "linux" => {
            match run(r, "systemd-analyze", &["time"], QUICK) {
                Ok(t) => match boot::parse_systemd_time(&t) {
                    Ok(secs) => {
                        f.system = Some(SystemBoot {
                            at: None,
                            secs: Some(secs),
                            until: Until::Services,
                        })
                    }
                    Err(why) => f.unavailable = Some(why),
                },
                Err(e) => f.unavailable = Some(why("systemd-analyze", &e)),
            }
            if f.unavailable.is_none() {
                match run(r, "systemd-analyze", &["blame", "--no-pager"], QUICK) {
                    Ok(t) => match boot::parse_systemd_blame(&t) {
                        Ok(steps) => f.steps = steps,
                        Err(why) => f.unavailable = Some(why),
                    },
                    Err(e) => f.unavailable = Some(why("systemd-analyze", &e)),
                }
            }
        }
        "windows" => {
            // The newest 64 events, as many as the reader takes.
            let args = [
                "qe",
                "Microsoft-Windows-Diagnostics-Performance/Operational",
                "/q:*[System[(EventID >= 100 and EventID <= 110)]]",
                "/c:64",
                "/rd:true",
                "/f:xml",
            ];
            let log = run(r, "wevtutil", &args, SLOW)
                .map_err(|e| why("wevtutil", &e))
                .and_then(|t| boot::parse_windows_boots(&t, windows_time));
            let log = match log {
                Ok(log) => log,
                Err(why) => {
                    f.unavailable = Some(why);
                    return f;
                }
            };
            f.unavailable = match (&log.newest, log.undated) {
                (Some(_), 0) => None,
                (Some(_), 1) => {
                    Some("One more entry of Windows has no date that Dyno can read, so nobody knows which start-up it belongs to.".into())
                }
                (Some(_), n) => Some(format!(
                    "{n} more entries of Windows have no date that Dyno can read, so nobody knows which start-up they belong to."
                )),
                // Windows writes it some minutes after a start-up.
                (None, 0) => Some("Windows has not written yet how long a start-up took and what slowed it.".into()),
                (None, _) => {
                    Some("Dyno can't read the dates in Windows' log of start-ups, so it doesn't know what slowed the last one.".into())
                }
            };
            (f.system, f.steps) = log.newest.map_or((None, Vec::new()), |(boot, steps)| (Some(boot), steps));
        }
        "macos" => {
            if let Ok(t) = run(r, "/usr/sbin/sysctl", &["kern.boottime"], QUICK) {
                f.started_at = boot::parse_macos_boottime(&t);
            }
            f.unavailable =
                Some("macOS keeps no record of what slowed start-up; Dyno shows how long each start-up took until it settled.".into());
        }
        _ => f.unavailable = Some("This system keeps no boot breakdown Dyno can read.".into()),
    }
    f
}

/// Energy impact per process where the OS reports it (macOS), or why not.
pub fn energy(r: &dyn ToolRunner, os: &str) -> Result<Vec<EnergySample>, String> {
    match os {
        "macos" => run(
            r,
            "/usr/bin/top",
            &["-l", "2", "-s", "1", "-n", "40", "-o", "power", "-stats", "pid,command,power"],
            SLOW,
        )
        .map_err(|e| why("top", &e))
        .and_then(|t| usage::parse_top_power(&t)),
        "windows" => Err("Windows reports energy per app only through event tracing, which needs administrator rights.".into()),
        _ => Err("This system has no per-app energy meter an ordinary program can read.".into()),
    }
}

/// GPU use per process. `pause` is how long to wait between the two macOS reads (a rate needs two).
pub fn gpu_report(r: &dyn ToolRunner, os: &str, pause: Duration) -> GpuReport {
    match os {
        "macos" => {
            let read =
                || run(r, "/usr/sbin/ioreg", &["-r", "-c", "AGXAccelerator", "-l", "-w0"], QUICK).map(|t| gpu::parse_ioreg_gpu_time(&t));
            let started = std::time::Instant::now();
            macos_gpu(read, || started.elapsed(), || std::thread::sleep(pause))
        }
        "windows" => match r.run(
            "typeperf",
            &["\\GPU Engine(*)\\Utilization Percentage".to_string(), "-sc".into(), "1".into()],
            QUICK,
        ) {
            Ok(t) => gpu_read(gpu::parse_typeperf_gpu(&t).map(|p| (p, 0)), "GPU Engine performance counters"),
            Err(e) => unavailable(&why("typeperf", &e)),
        },
        _ => match run(r, "nvidia-smi", &["pmon", "-c", "1", "-s", "um"], QUICK) {
            Ok(t) => gpu_read(gpu::parse_nvidia_pmon(&t), "nvidia-smi pmon"),
            Err(PlatformError::Unsupported(_)) => {
                unavailable("Per-process GPU use on Linux needs the vendor's tool (NVIDIA's nvidia-smi); none was found.")
            }
            Err(e) => unavailable(&why("nvidia-smi", &e)),
        },
    }
}

type GpuTimes = Vec<(dyno_core::process::Pid, String, u64)>;

/// The rate between two reads. The moment of each is taken before it: a time that contained the reads themselves would make the use too low.
fn macos_gpu(read: impl Fn() -> Result<GpuTimes, PlatformError>, clock: impl Fn() -> Duration, pause: impl Fn()) -> GpuReport {
    let timed = || Ok((clock(), read()?));
    let both = timed().and_then(|first| {
        pause();
        Ok((first, timed()?))
    });
    let ((began, first), (at, second)) = match both {
        Ok(both) => both,
        Err(e) => return unavailable(&why("ioreg", &e)),
    };
    if first.is_empty() && second.is_empty() {
        return unavailable("This Mac's graphics driver does not report per-process use.");
    }
    let elapsed = at.saturating_sub(began).as_millis().max(1) as u64;
    GpuReport {
        processes: gpu::macos_rates(&first, &second, elapsed),
        left_out: 0,
        source: Some("ioreg (accelerator client time)".into()),
        unavailable: None,
    }
}

fn gpu_read(read: Result<(Vec<GpuProcess>, u32), String>, source: &str) -> GpuReport {
    match read {
        Ok((processes, left_out)) => GpuReport {
            processes,
            left_out,
            source: Some(source.into()),
            unavailable: None,
        },
        Err(why) => unavailable(&why),
    }
}

fn unavailable(why: &str) -> GpuReport {
    GpuReport {
        unavailable: Some(why.into()),
        ..Default::default()
    }
}

/// Whether the registry has this key, named as `reg` names it (`HKLM\\...`, `HKCU\\...`).
///
/// # Errors
/// Windows doesn't say, or this isn't Windows.
pub fn registry_has(key: &str) -> Result<bool, String> {
    #[cfg(windows)]
    {
        crate::windows::facts::has_key(key)
    }
    #[cfg(not(windows))]
    Err(format!("This system has no registry for {key}."))
}

/// The installed software, as the system lists it. `has_key` is [`registry_has`]: `reg` ends the same way for a key that isn't there and
/// for one that it may not read, and its words are translated.
///
/// # Errors
/// Nothing could be read. When only a part could not, [`SoftwareInventory::left_out`] says so.
pub fn software_list(r: &dyn ToolRunner, os: &str, has_key: &dyn Fn(&str) -> Result<bool, String>) -> Result<SoftwareInventory, String> {
    match os {
        "macos" => {
            let tool = "/usr/sbin/system_profiler";
            let text =
                run(r, tool, &["SPApplicationsDataType", "-json"], Duration::from_secs(90)).map_err(|e| why("system_profiler", &e))?;
            let items = software::parse_system_profiler(&text).map_err(|e| format!("system_profiler could not be used: {e}."))?;
            Ok(SoftwareInventory::from_items(items))
        }
        "windows" => {
            let keys = [
                "HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                "HKLM\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            ];
            let mut items = Vec::new();
            let mut refused = Vec::new();
            for key in keys {
                match run(r, "reg", &["query", key, "/s"], SLOW) {
                    Ok(t) => match software::parse_reg_uninstall(&t) {
                        Ok(found) => items.extend(found),
                        Err(why) => refused.push((key, why)),
                    },
                    Err(e) => match has_key(key) {
                        // Nothing was ever installed there.
                        Ok(false) => {}
                        Ok(true) => refused.push((key, why("reg", &e))),
                        Err(unknown) => refused.push((key, format!("{} {unknown}", why("reg", &e)))),
                    },
                }
            }
            let Some((_, first)) = refused.first() else {
                return Ok(SoftwareInventory::from_items(items));
            };
            if refused.len() == keys.len() {
                return Err(first.clone());
            }
            let places: Vec<_> = refused.iter().map(|(key, why)| format!("{key} could not be read: {why}")).collect();
            Ok(SoftwareInventory {
                left_out: Some(places.join(" ")),
                ..SoftwareInventory::from_items(items)
            })
        }
        _ => {
            // Who made a package comes with the same call. `Maintainer`: manpages.debian.org/trixie/dpkg/dpkg-query.1.en.html. `VENDOR`,
            // and nothing instead of "(none)" for a package without one: rpm.org/docs/6.0.x/man/rpm-queryformat.7.
            let attempts: [(&str, &[&str]); 3] = [
                ("dpkg-query", &["-W", "-f=${Package}\t${Version}\t${Maintainer}\n"]),
                (
                    "rpm",
                    &["-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%|VENDOR?{%{VENDOR}}:{}|\n"],
                ),
                ("pacman", &["-Q"]),
            ];
            // A system can have the tool of another one, with an empty list. So the first that names a package counts.
            let (mut is_empty, mut failed) = (false, Vec::new());
            for (program, args) in attempts {
                let read = match run(r, program, args, SLOW) {
                    Ok(t) => software::parse_package_list(&t, program),
                    // This system has another one.
                    Err(PlatformError::Unsupported(_)) => continue,
                    Err(e) => Err(why(program, &e)),
                };
                match read {
                    Ok(items) if items.is_empty() => is_empty = true,
                    Ok(items) => return Ok(SoftwareInventory::from_items(items)),
                    Err(why) => {
                        log::warn!("{program} did not give its list of packages: {why}");
                        failed.push(why);
                    }
                }
            }
            match failed.is_empty() {
                true if is_empty => Ok(SoftwareInventory::from_items(Vec::new())),
                true => Err("No package manager Dyno knows (dpkg, rpm, pacman) answered.".into()),
                false => Err(failed.join(" ")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issues::testing::Scripted;

    fn ok(s: &str) -> Result<String, PlatformError> {
        Ok(s.to_string())
    }

    fn fail(m: &str) -> Result<String, PlatformError> {
        Err(PlatformError::Failed(m.to_string()))
    }

    const NOW: Timestamp = Timestamp(1_000);

    /// The real list of the computer that runs the tests. It is only read.
    #[cfg(target_os = "linux")]
    #[test]
    fn dpkg_query_names_who_made_most_packages() {
        if !matches!(std::fs::exists("/usr/bin/dpkg-query"), Ok(true)) {
            paddock_testkit::not_measured!("this system has no dpkg-query", "run it on Debian or Ubuntu");
        }
        let list = software_list(&crate::runner::SystemRunner, "linux", &|_| Ok(false)).unwrap();
        let known = |of: fn(&software::SoftwareItem) -> bool| list.items.iter().filter(|i| of(i)).count();
        let (all, publishers) = (list.items.len(), known(|i| i.publisher.is_some()));
        assert!(all > 20, "only {all} packages");
        assert_eq!(known(|i| i.version.is_some()), all, "each has a version");
        assert!(publishers * 2 > all, "{publishers} of {all} have a publisher");
        let cut = known(|i| i.publisher.as_deref().is_some_and(|p| p.contains(['<', '\t'])));
        assert_eq!(cut, 0, "an address or a field too much");
    }

    #[test]
    fn sleep_per_os_and_when_a_tool_refuses() {
        let r = Scripted::new(vec![
            ok("Assertion status system-wide:\nListed by owning process:\n   pid 1(Zoom): [0x1] 00:01:00 PreventUserIdleDisplaySleep named: \"call\"\n"),
            ok("2026-10-23 08:01:12 +0800 Wake  Wake from Normal Sleep : due to EC.LidOpen\n"),
        ]);
        let s = sleep_report(&r, "macos", NOW);
        assert_eq!(s.blockers.items().unwrap().len(), 1);
        assert_eq!(s.at, NOW);
        assert_eq!(s.wakes.value().unwrap().events.len(), 1);
        assert_eq!(r.calls.lock().unwrap()[0].0, "/usr/bin/pmset");

        let r = Scripted::new(vec![fail("Access is denied."), ok("Wake History Count - 0\n")]);
        let s = sleep_report(&r, "windows", NOW);
        assert!(matches!(s.blockers, ListOrReason::Unavailable(why) if why.contains("administrator")));
        assert!(s.wakes.value().unwrap().events.is_empty(), "Windows says that there was none");

        let r = Scripted::new(vec![ok(
            "WHO UID USER PID COMM WHAT WHY MODE\nFirefox 1000 sam 2210 firefox sleep Playing audio block\n",
        )]);
        let s = sleep_report(&r, "linux", NOW);
        assert_eq!(s.blockers.items().unwrap().len(), 1);
        assert!(s.wakes.unavailable_reason().is_some());

        assert!(sleep_report(&Scripted::new(vec![]), "freebsd", NOW).blockers.items().is_none());
    }

    /// The idle rule asks for this every few seconds while its warning runs. A Mac needs seconds to print the log of its wakes.
    #[test]
    fn what_keeps_the_computer_awake_is_one_quick_question() {
        let r = Scripted::new(vec![ok(
            "Assertion status system-wide:\nListed by owning process:\n   pid 1(Zoom): [0x1] 00:01:00 PreventUserIdleDisplaySleep named: \"call\"\n",
        )]);
        assert_eq!(sleep_blockers(&r, "macos").items().unwrap().len(), 1);
        let calls = r.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, ["-g", "assertions"]);
    }

    #[test]
    fn boot_facts_per_os() {
        let r = Scripted::new(vec![
            ok("Startup finished in 3.0s (kernel) + 20.0s (userspace) = 23.0s\n"),
            ok("12.0s slow.service\n1.0s fast.service\n"),
        ]);
        let f = boot_facts(&r, "linux");
        let linux = SystemBoot {
            at: None,
            secs: Some(23.0),
            until: Until::Services,
        };
        assert_eq!(f.system, Some(linux));
        assert_eq!(f.steps[0].name, "slow.service");
        let f = boot_facts(&Scripted::new(vec![fail("systemd-analyze: not found")]), "linux");
        assert!(f.unavailable.is_some() && f.steps.is_empty());
        let time = "Startup finished in 3.0s (kernel) = 3.0s\n";
        for (answers, has_length) in [(vec![ok("garbage")], false), (vec![ok(time), ok("garbage")], true)] {
            let f = boot_facts(&Scripted::new(answers), "linux");
            assert_eq!(f.system.is_some(), has_length);
            assert!(f.unavailable.unwrap().contains("does not understand"));
        }

        let f = boot_facts(&Scripted::new(vec![ok("kern.boottime: { sec = 1792628306, usec = 0 } x")]), "macos");
        assert_eq!(f.started_at, Some(Timestamp(1_792_628_306_000)));
        assert!(f.unavailable.unwrap().contains("macOS keeps no record"));
        assert!(boot_facts(&Scripted::new(vec![]), "plan9").unavailable.is_some());
    }

    #[test]
    fn only_windows_is_asked_for_the_start_in_its_log() {
        let one = "<Event xmlns='x'><System><EventID>27</EventID><TimeCreated SystemTime='2026-12-31T07:00:00.5Z'/></System>\
                   <EventData><Data Name='BootType'>1</Data></EventData></Event>";
        let r = Scripted::new(vec![ok(one)]);
        assert_eq!(logged_start(&r, "windows"), Ok(windows_time("2026-12-31T07:00:00.5Z")));
        assert!(r.calls.lock().unwrap()[0].1.iter().any(|a| a.contains("EventID=27")));
        assert!(logged_start(&Scripted::new(vec![fail("denied")]), "windows")
            .unwrap_err()
            .contains("denied"));
        for os in ["macos", "linux"] {
            let r = Scripted::new(vec![]);
            assert_eq!(logged_start(&r, os), Ok(None));
            assert!(r.calls.lock().unwrap().is_empty(), "{os}");
        }
    }

    /// The page never says a wrong reason: nothing written, no date that can be read, and a tool that failed are three things (405).
    #[test]
    fn what_windows_says_of_its_start_ups() {
        let slow = |began: &str| {
            format!(
                "<Event xmlns='x'><System><EventID>101</EventID></System><EventData><Data Name='StartTime'>{began}</Data>\
                 <Data Name='Name'>App</Data><Data Name='TotalTime'>9000</Data></EventData></Event>\n"
            )
        };
        let good = slow("2026-12-31T07:00:00.1234567Z");
        let says = |log: String| {
            let r = Scripted::new(vec![ok(&log)]);
            let f = boot_facts(&r, "windows");
            let calls = r.calls.lock().unwrap();
            assert!(calls.len() == 1 && calls[0].1.iter().any(|a| a.contains("EventID >= 100 and EventID <= 110")));
            (f.system.is_some(), f.steps.len(), f.unavailable)
        };
        let because = |words: &str| Some(words.to_owned());
        assert_eq!(says(good.clone()), (true, 1, None));
        assert_eq!(windows_time("2015-10-26T17:21:20.785438400Z"), Some(Timestamp(1_445_880_080_785)));
        assert_eq!(
            says(String::new()),
            (
                false,
                0,
                because("Windows has not written yet how long a start-up took and what slowed it.")
            )
        );
        let unread = "Dyno can't read the dates in Windows' log of start-ups, so it doesn't know what slowed the last one.";
        assert_eq!(says(slow("soon")), (false, 0, because(unread)));
        let one = "One more entry of Windows has no date that Dyno can read, so nobody knows which start-up it belongs to.";
        assert_eq!(says(good.clone() + &slow("")), (true, 1, because(one)));
        let two = "2 more entries of Windows have no date that Dyno can read, so nobody knows which start-up they belong to.";
        assert_eq!(says(good + &slow("") + &slow("soon")), (true, 1, because(two)));
        assert_eq!(
            says("garbage".into()),
            (false, 0, because("Dyno does not understand what wevtutil says."))
        );
        let f = boot_facts(&Scripted::new(vec![fail("denied")]), "windows");
        assert!(f.system.is_none() && f.unavailable.unwrap().contains("denied"));
    }

    #[test]
    fn energy_only_where_the_os_reports_it() {
        let r = Scripted::new(vec![ok("PID COMMAND POWER\n5 thing 4.5\n")]);
        assert_eq!(energy(&r, "macos").unwrap()[0].impact, 4.5);
        assert!(energy(&Scripted::new(vec![fail("x")]), "macos").is_err());
        assert!(energy(&Scripted::new(vec![ok("garbage")]), "macos").is_err());
        assert!(energy(&r, "windows").unwrap_err().contains("administrator"));
        assert!(energy(&r, "linux").is_err());
    }

    /// Each read takes four seconds here, and a program uses the card half of the time.
    #[test]
    fn the_time_of_the_second_read_is_no_part_of_the_rate() {
        let millis = std::cell::Cell::new(0u64);
        let read = || {
            let used = millis.get() * 1_000_000 / 2;
            millis.set(millis.get() + 4_000);
            Ok(vec![(9, "game".to_string(), used)])
        };
        let g = macos_gpu(read, || Duration::from_millis(millis.get()), || millis.set(millis.get() + 1_000));
        assert_eq!(g.processes[0].gpu_percent, 50.0);
    }

    #[test]
    fn gpu_per_os() {
        let io1 =
            "  |     \"IOUserClientCreator\" = \"pid 433, WindowServer\"\n  |     \"AppUsage\" = ({\"accumulatedGPUTime\"=1000000000})\n";
        let io2 =
            "  |     \"IOUserClientCreator\" = \"pid 433, WindowServer\"\n  |     \"AppUsage\" = ({\"accumulatedGPUTime\"=1200000000})\n";
        // clock: data — the time between two scripted readings
        let g = gpu_report(&Scripted::new(vec![ok(io1), ok(io2)]), "macos", Duration::from_millis(20));
        assert_eq!(g.processes.len(), 1);
        assert!(g.processes[0].gpu_percent > 0.0);
        let g = gpu_report(&Scripted::new(vec![ok(""), ok("")]), "macos", Duration::ZERO);
        assert!(g.unavailable.unwrap().contains("does not report"));
        assert!(gpu_report(&Scripted::new(vec![fail("nope")]), "macos", Duration::ZERO)
            .unavailable
            .is_some());

        let t = "\"(PDH-CSV 4.0)\",\"\\\\PC\\GPU Engine(pid_9_luid_0x0_0x1_phys_0_eng_0_engtype_3D)\\Utilization Percentage\"\n\"10/23/2026 10:00:00.1\",\"12.5\"\n";
        let g = gpu_report(&Scripted::new(vec![ok(t)]), "windows", Duration::ZERO);
        assert_eq!(g.processes[0].pid, 9);
        let unseen = gpu_report(
            &Scripted::new(vec![ok("\"(PDH-CSV 4.0)\",\"\\\\PC\\x\"\n")]),
            "windows",
            Duration::ZERO,
        );
        assert!(
            unseen.unavailable.is_some(),
            "nobody has seen what it says when nothing uses the card (1173)"
        );
        let odd = gpu_report(&Scripted::new(vec![ok("Error: no such counter")]), "windows", Duration::ZERO);
        assert!(odd.unavailable.is_some(), "an answer that says nothing is not an idle GPU");

        let g = gpu_report(
            &Scripted::new(vec![ok("# gpu pid type sm mem enc dec fb command\n0 7 G 10 2 - - 50 x\n")]),
            "linux",
            Duration::ZERO,
        );
        assert_eq!(g.processes[0].pid, 7);
        let odd = gpu_report(&Scripted::new(vec![ok("garbage")]), "linux", Duration::ZERO);
        assert!(odd.unavailable.is_some());
        let g = gpu_report(
            &Scripted::new(vec![Err(PlatformError::Unsupported("nvidia-smi is not available".into()))]),
            "linux",
            Duration::ZERO,
        );
        assert!(g.unavailable.unwrap().contains("vendor"));
    }

    #[test]
    fn software_per_os() {
        let there = |_: &str| Ok(true);
        let sp = r#"{"SPApplicationsDataType":[{"_name":"Safari","version":"26"}]}"#;
        assert_eq!(software_list(&Scripted::new(vec![ok(sp)]), "macos", &there).unwrap().items.len(), 1);
        for odd in [fail("x"), ok("no list"), ok("{}")] {
            assert!(software_list(&Scripted::new(vec![odd]), "macos", &there).is_err());
        }
        let reg = "HKEY_LOCAL_MACHINE\\x\n    DisplayName    REG_SZ    Editor\n";
        let w = software_list(&Scripted::new(vec![ok(reg), fail("no key"), ok("")]), "windows", &there).unwrap();
        assert_eq!(w.items.len(), 1);
        let gap = w.left_out.expect("one of the three places is missing");
        assert!(gap.contains("could not be read: ") && gap.contains("no key"), "{gap}");
        // Windows itself says whether the key is there.
        let without = |says: Result<bool, String>| {
            let tools = Scripted::new(vec![ok(reg), fail("exit 1"), fail("exit 1")]);
            software_list(&tools, "windows", &|_| says.clone()).unwrap()
        };
        assert_eq!(without(Ok(false)).left_out, None, "nothing was ever installed there");
        assert!(without(Ok(true)).left_out.is_some());
        let gap = without(Err("Registry error 5.".into())).left_out.unwrap();
        assert!(gap.contains("exit 1") && gap.contains("Registry error 5."), "{gap}");
        let odd = software_list(&Scripted::new(vec![ok(reg), ok("garbage"), ok("")]), "windows", &there).unwrap();
        assert!(odd.left_out.unwrap().contains("does not understand"));
        let all = software_list(&Scripted::new(vec![ok(reg), ok(""), ok("")]), "windows", &there).unwrap();
        assert_eq!(all.left_out, None);
        assert!(software_list(&Scripted::new(vec![fail("a"), fail("b"), fail("c")]), "windows", &there).is_err());
        let l = software_list(&Scripted::new(vec![fail("no dpkg"), ok("bash\t5.2-1\n")]), "linux", &there).unwrap();
        assert_eq!(l.items[0].name, "bash");
        let linux = |answers| software_list(&Scripted::new(answers), "linux", &there).map(|l| l.items.len());
        let missing = || Err(PlatformError::Unsupported("not here".into()));
        assert!(linux(vec![missing(), missing(), missing()])
            .unwrap_err()
            .contains("package manager"));
        assert_eq!(linux(vec![ok(""), ok("bash\t5.2-1\n")]), Ok(1), "dpkg on a system of rpm");
        assert_eq!(linux(vec![ok(""), missing(), missing()]), Ok(0));
        // "None" only when each that is here says so.
        assert!(linux(vec![fail("locked"), ok(""), missing()]).unwrap_err().contains("locked"));
        assert!(linux(vec![ok("garbage\n"), missing(), missing()])
            .unwrap_err()
            .contains("dpkg-query"));
    }

    /// Only looks. The names are made up, so nobody has them.
    #[cfg(windows)]
    #[test]
    fn windows_tells_a_key_that_is_not_there() {
        assert_eq!(registry_has(r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall"), Ok(true));
        assert_eq!(registry_has(r"HKCU\Software\Paddock made-up key 481\Uninstall"), Ok(false));
        assert_eq!(registry_has(r"HKLM\Software\Paddock made-up key 481"), Ok(false));
        assert!(registry_has(r"HKXX\Software").is_err());
    }
}
