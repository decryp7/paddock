//! The helper's sensor readings (ADR 0027 WP-6): Linux sysfs (thermal zones, hwmon fans, RAPL energy; the energy counters are
//! root-only since the 2020 side-channel fix), macOS `powermetrics` (root), Windows `MSAcpi_ThermalZoneTemperature` (WMI
//! `root/wmi`, administrators). The sysfs readers take the `/sys` root so a test builds a tree in a temporary folder; the text
//! parsers are pure. The helper reads only these fixed places; no request names a path.

use crate::runner::ToolRunner;
use dyno_core::helper::HelperHost;
use dyno_core::helper_counters::{CounterReader, CounterValue, EnergyDomain, FanSpeed, ThermalZone, MAX_ENTRIES, NO_MAC_TEMPERATURES};
use dyno_core::helper_requests::CounterId;
use dyno_core::ports::PlatformError;
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
const POWERMETRICS: &str = "/usr/bin/powermetrics";
const MSACPI: &str = "Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature | Select-Object InstanceName,CurrentTemperature | ConvertTo-Json -Compress";
/// The largest sensor file or tool output read.
const MAX_TEXT: u64 = 1 << 20;

fn read_small(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(4096).read_to_string(&mut text).ok()?;
    Some(text.trim().to_string())
}

fn entries(dir: &Path, prefix: &str) -> Vec<std::path::PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<_> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect();
    v.sort();
    v.truncate(MAX_ENTRIES);
    v
}

/// Thermal zones (`class/thermal/thermal_zone*/{type,temp}`) and hwmon temperatures (`class/hwmon/hwmon*/temp*_input`).
pub fn linux_thermal(sys: &Path) -> Vec<ThermalZone> {
    let mut out = Vec::new();
    for zone in entries(&sys.join("class/thermal"), "thermal_zone") {
        let Some(milli) = read_small(&zone.join("temp")).and_then(|t| t.parse::<i32>().ok()) else {
            continue;
        };
        let label = read_small(&zone.join("type")).unwrap_or_else(|| "thermal zone".into());
        out.push(ThermalZone {
            label,
            milli_celsius: milli,
        });
    }
    for hw in entries(&sys.join("class/hwmon"), "hwmon") {
        let name = read_small(&hw.join("name")).unwrap_or_else(|| "hwmon".into());
        for t in entries(&hw, "temp").into_iter().filter(|p| p.to_string_lossy().ends_with("_input")) {
            let Some(milli) = read_small(&t).and_then(|x| x.parse::<i32>().ok()) else {
                continue;
            };
            let stem = t.file_name().map(|n| n.to_string_lossy().replace("_input", "")).unwrap_or_default();
            let label = read_small(&hw.join(format!("{stem}_label"))).unwrap_or_else(|| format!("{name} {stem}"));
            out.push(ThermalZone {
                label,
                milli_celsius: milli,
            });
        }
    }
    out.truncate(MAX_ENTRIES);
    out
}

/// Fans (`class/hwmon/hwmon*/fan*_input`, rpm).
pub fn linux_fans(sys: &Path) -> Vec<FanSpeed> {
    let mut out = Vec::new();
    for hw in entries(&sys.join("class/hwmon"), "hwmon") {
        let name = read_small(&hw.join("name")).unwrap_or_else(|| "hwmon".into());
        for f in entries(&hw, "fan").into_iter().filter(|p| p.to_string_lossy().ends_with("_input")) {
            let Some(rpm) = read_small(&f).and_then(|x| x.parse::<u32>().ok()) else {
                continue;
            };
            let stem = f.file_name().map(|n| n.to_string_lossy().replace("_input", "")).unwrap_or_default();
            let label = read_small(&hw.join(format!("{stem}_label"))).unwrap_or_else(|| format!("{name} {stem}"));
            out.push(FanSpeed { label, rpm });
        }
    }
    out.truncate(MAX_ENTRIES);
    out
}

/// RAPL energy domains (`class/powercap/intel-rapl*/{name,energy_uj,max_energy_range_uj}`), cumulative microjoules.
pub fn linux_rapl(sys: &Path) -> Result<Vec<EnergyDomain>, PlatformError> {
    let mut out = Vec::new();
    let mut denied = false;
    for d in entries(&sys.join("class/powercap"), "intel-rapl:")
        .into_iter()
        .chain(entries(&sys.join("class/powercap"), "amd-rapl:"))
    {
        match std::fs::read_to_string(d.join("energy_uj")) {
            Ok(t) => {
                let Ok(uj) = t.trim().parse::<u64>() else { continue };
                out.push(EnergyDomain {
                    label: read_small(&d.join("name")).unwrap_or_else(|| "energy".into()),
                    microjoules: Some(uj),
                    wraps_at_microjoules: read_small(&d.join("max_energy_range_uj")).and_then(|x| x.parse().ok()),
                    milliwatts: None,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => denied = true,
            Err(_) => {}
        }
    }
    match (out.is_empty(), denied) {
        (true, true) => Err(PlatformError::AccessDenied(
            "The CPU energy counters are readable only by an administrator.".into(),
        )),
        (true, false) => Err(PlatformError::Unsupported(
            "This computer does not publish CPU energy counters.".into(),
        )),
        _ => Ok(out),
    }
}

/// `powermetrics` text: lines such as `CPU Power: 1234 mW` and `Fan: 2150 rpm`.
///
/// Empty is an answer: it prints its other lines on a Mac that has no such sensors, as in a virtual machine.
pub fn parse_powermetrics(text: &str) -> (Vec<EnergyDomain>, Vec<FanSpeed>) {
    let mut energy = Vec::new();
    let mut fans = Vec::new();
    for line in text.lines().take(20_000) {
        let Some((key, val)) = line.split_once(':') else { continue };
        let (key, val) = (key.trim(), val.trim());
        let number = |unit: &str| val.strip_suffix(unit).and_then(|n| n.trim().parse::<f64>().ok());
        if let Some(mw) = number("mW") {
            if key.ends_with("Power") || key.contains("Power (") {
                energy.push(EnergyDomain {
                    label: key.chars().take(64).collect(),
                    microjoules: None,
                    wraps_at_microjoules: None,
                    milliwatts: Some(mw.clamp(0.0, f64::from(u32::MAX)) as u32),
                });
            }
        } else if key.to_ascii_lowercase().starts_with("fan") {
            if let Some(rpm) = number("rpm") {
                fans.push(FanSpeed {
                    label: key.chars().take(64).collect(),
                    rpm: rpm.clamp(0.0, f64::from(u32::MAX)) as u32,
                });
            }
        }
    }
    energy.truncate(MAX_ENTRIES);
    fans.truncate(MAX_ENTRIES);
    (energy, fans)
}

/// `MSAcpi_ThermalZoneTemperature` rows as JSON; `CurrentTemperature` is tenths of a kelvin. A bare object (one zone) is
/// accepted as well as an array, and nothing at all is a computer without zones.
///
/// # Errors
/// It is something else.
pub fn parse_msacpi(text: &str) -> Result<Vec<ThermalZone>, String> {
    let not_understood = || dyno_core::metrics::not_understood("PowerShell");
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if text.len() as u64 > MAX_TEXT {
        return Err(not_understood());
    }
    let rows = match serde_json::from_str(text) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(v @ serde_json::Value::Object(_)) => vec![v],
        Ok(serde_json::Value::Null) => Vec::new(),
        Ok(_) | Err(_) => return Err(not_understood()),
    };
    let zones = rows
        .iter()
        .filter_map(|r| {
            let tenths_k = r.get("CurrentTemperature")?.as_f64()?;
            let milli = (tenths_k * 100.0 - 273_150.0).round();
            // A zone that reports 0 K or something absurd is a firmware placeholder.
            (-100_000.0..=300_000.0).contains(&milli).then(|| ThermalZone {
                label: r
                    .get("InstanceName")
                    .and_then(|n| n.as_str())
                    .unwrap_or("thermal zone")
                    .chars()
                    .take(64)
                    .collect(),
                milli_celsius: milli as i32,
            })
        })
        .take(MAX_ENTRIES)
        .collect();
    Ok(zones)
}

/// What one `powermetrics` run gave: the CPU power domains and the fans.
type PowerReading = Result<(Vec<EnergyDomain>, Vec<FanSpeed>), PlatformError>;

/// The real reader of this system.
pub struct SystemCounters {
    host: HelperHost,
    sys: std::path::PathBuf,
    runner: Box<dyn ToolRunner>,
    /// Set once `powermetrics` refused the `smc` sampler (Apple silicon): later queries ask for `cpu_power` alone at once.
    no_smc: std::sync::atomic::AtomicBool,
    /// Where Windows' own tools lie, when a test says it. The real one is asked of Windows.
    system: Option<std::path::PathBuf>,
}

impl SystemCounters {
    /// A reader for `host` (sysfs at `/sys`).
    pub fn new(host: HelperHost, runner: Box<dyn ToolRunner>) -> SystemCounters {
        SystemCounters {
            host,
            sys: "/sys".into(),
            runner,
            no_smc: std::sync::atomic::AtomicBool::new(false),
            system: None,
        }
    }

    /// A reader of a sysfs tree elsewhere (tests).
    pub fn with_sys_root(mut self, sys: impl Into<std::path::PathBuf>) -> SystemCounters {
        self.sys = sys.into();
        self
    }

    /// Names the folder of Windows' own tools (tests).
    pub fn with_system_folder(mut self, folder: impl Into<std::path::PathBuf>) -> SystemCounters {
        self.system = Some(folder.into());
        self
    }

    /// `powermetrics` with the samplers this Mac has: Intel Macs offer `smc` (fans), Apple silicon does not ("unrecognized
    /// sampler"), so the call is repeated with `cpu_power` alone, and later calls ask for `cpu_power` alone at once.
    fn powermetrics(&self) -> PowerReading {
        use std::sync::atomic::Ordering;
        let run = |samplers: &str| {
            let args = ["--samplers", samplers, "-n", "1", "-i", "200"].map(String::from);
            self.runner.run(POWERMETRICS, &args, TIMEOUT)
        };
        let text = if self.no_smc.load(Ordering::Relaxed) {
            run("cpu_power")?
        } else {
            match run("cpu_power,smc") {
                Err(PlatformError::Failed(m)) if m.contains("unrecognized sampler") => {
                    log::info!("powermetrics has no smc sampler here (Apple silicon); later reads ask for cpu_power alone");
                    self.no_smc.store(true, Ordering::Relaxed);
                    run("cpu_power")?
                }
                other => other?,
            }
        };
        Ok(parse_powermetrics(&text))
    }

    /// One reading. `powermetrics` is the shared run of a macOS query, read at most once by [`CounterReader::read_many`].
    fn read_one(&self, id: CounterId, powermetrics: &mut Option<PowerReading>) -> Result<CounterValue, PlatformError> {
        let mut shared = || powermetrics.get_or_insert_with(|| self.powermetrics()).clone();
        match (self.host, id) {
            (HelperHost::Linux, CounterId::Thermal) => Ok(CounterValue::Thermal(linux_thermal(&self.sys))),
            (HelperHost::Linux, CounterId::Fans) => Ok(CounterValue::Fans(linux_fans(&self.sys))),
            (HelperHost::Linux, CounterId::CpuEnergy) => linux_rapl(&self.sys).map(CounterValue::CpuEnergy),
            (HelperHost::Macos, CounterId::CpuEnergy) => match shared()?.0 {
                e if e.is_empty() => Err(nothing("CPU power (powermetrics listed none, as in a virtual machine)")),
                e => Ok(CounterValue::CpuEnergy(e)),
            },
            (HelperHost::Macos, CounterId::Fans) => match shared()?.1 {
                f if f.is_empty() => Err(nothing("fan speeds (Apple silicon Macs have no smc sampler)")),
                f => Ok(CounterValue::Fans(f)),
            },
            (HelperHost::Macos, CounterId::Thermal) => Err(PlatformError::Unsupported(NO_MAC_TEMPERATURES.into())),
            (HelperHost::Windows, CounterId::Thermal) => {
                let system = self.system.clone().map_or_else(crate::system_powershell::system_folder, Ok)?;
                let tool = crate::system_powershell::system_powershell(&system, MSACPI);
                // "Not supported": the machine has no ACPI thermal zone class (a virtual machine), not a failure to explain.
                let text = match self.runner.run_text(&tool, TIMEOUT) {
                    Err(e) if e.to_string().contains("Not supported") => return Err(nothing("thermal zones")),
                    other => other?,
                };
                let zones = parse_msacpi(&text).map_err(PlatformError::Failed)?;
                if zones.is_empty() {
                    Err(nothing("thermal zones"))
                } else {
                    Ok(CounterValue::Thermal(zones))
                }
            }
            (HelperHost::Windows, CounterId::Fans) => Err(nothing("fan speeds")),
            (HelperHost::Windows, CounterId::CpuEnergy) => Err(nothing("CPU energy")),
        }
    }
}

fn nothing(what: &str) -> PlatformError {
    PlatformError::Unsupported(format!("This computer does not report {what} to software."))
}

impl CounterReader for SystemCounters {
    /// One `powermetrics` run serves every macOS reading of the query (ADR 0108 DY-1); the others are file reads or one tool
    /// run each, and a query names each id once.
    fn read_many(&self, ids: &[CounterId]) -> Vec<Result<CounterValue, PlatformError>> {
        let mut powermetrics = None;
        ids.iter().map(|id| self.read_one(*id, &mut powermetrics)).collect()
    }
}

/// The memory slot reader: the family's own inventory reader, run as the helper's account (root on Linux, where the slot table
/// is root-only). Its layout type has no serial number field.
pub struct SystemMemory;

impl dyno_core::helper_memory::MemoryReader for SystemMemory {
    fn read(&self) -> dyno_core::inventory::MemoryLayout {
        let total = match sysinfo::System::new() {
            Ok(mut sys) => {
                sys.refresh_memory();
                sys.total_memory()
            }
            Err(why) => {
                log::warn!("installed RAM unavailable (sysinfo): {why}; the layout is read without a total");
                0
            }
        };
        crate::inventory::read_memory_layout(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::{Tool, ToolOutput};

    fn put(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    // The fake tree holds sysfs names such as `intel-rapl:0`; a Windows file name cannot contain a colon (it would name a data stream), so the
    // tree can only be built on a Unix host.
    #[cfg(unix)]
    #[test]
    fn a_sysfs_tree_gives_zones_fans_and_energy_domains() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let r = dir.path();
        put(r, "class/thermal/thermal_zone0/type", "acpitz\n");
        put(r, "class/thermal/thermal_zone0/temp", "47000\n");
        put(r, "class/hwmon/hwmon2/name", "coretemp\n");
        put(r, "class/hwmon/hwmon2/temp1_input", "51000\n");
        put(r, "class/hwmon/hwmon2/temp1_label", "Package id 0\n");
        put(r, "class/hwmon/hwmon3/name", "dell_smm\n");
        put(r, "class/hwmon/hwmon3/fan1_input", "2150\n");
        put(r, "class/powercap/intel-rapl:0/name", "package-0\n");
        put(r, "class/powercap/intel-rapl:0/energy_uj", "123456789\n");
        put(r, "class/powercap/intel-rapl:0/max_energy_range_uj", "262143328850\n");
        let zones = linux_thermal(r);
        assert_eq!(
            zones.iter().map(|z| (z.label.as_str(), z.milli_celsius)).collect::<Vec<_>>(),
            [("acpitz", 47_000), ("Package id 0", 51_000)]
        );
        assert_eq!(
            linux_fans(r),
            [FanSpeed {
                label: "dell_smm fan1".into(),
                rpm: 2150
            }]
        );
        let e = linux_rapl(r).unwrap();
        assert_eq!(
            (e[0].label.as_str(), e[0].microjoules, e[0].wraps_at_microjoules),
            ("package-0", Some(123_456_789), Some(262_143_328_850))
        );
    }

    #[test]
    fn missing_trees_are_empty_or_a_reason_never_a_panic() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        assert!(linux_thermal(dir.path()).is_empty() && linux_fans(dir.path()).is_empty());
        assert!(matches!(linux_rapl(dir.path()), Err(PlatformError::Unsupported(_))));
        let junk = paddock_testkit::private_tempdir().unwrap();
        put(junk.path(), "class/thermal/thermal_zone0/temp", "not a number");
        assert!(linux_thermal(junk.path()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_energy_counters_say_they_need_an_administrator() {
        use std::os::unix::fs::PermissionsExt;
        let dir = paddock_testkit::private_tempdir().unwrap();
        put(dir.path(), "class/powercap/intel-rapl:0/energy_uj", "1\n");
        let f = dir.path().join("class/powercap/intel-rapl:0/energy_uj");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Running as root reads it anyway; the assertion holds for both outcomes.
        match linux_rapl(dir.path()) {
            Err(PlatformError::AccessDenied(m)) => assert!(m.contains("administrator")),
            Ok(e) => assert_eq!(e.len(), 1),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn powermetrics_text_gives_power_and_fans() {
        let text = "**** Processor usage ****\nCPU Power: 1234 mW\nGPU Power: 56 mW\nCombined Power (CPU + GPU + ANE): 1300 mW\nFan: 2150 rpm\nCurrent pressure level: Nominal\n";
        let (e, f) = parse_powermetrics(text);
        assert_eq!(
            e.iter().map(|d| (d.label.as_str(), d.milliwatts)).collect::<Vec<_>>(),
            [
                ("CPU Power", Some(1234)),
                ("GPU Power", Some(56)),
                ("Combined Power (CPU + GPU + ANE)", Some(1300))
            ]
        );
        assert_eq!(
            f,
            [FanSpeed {
                label: "Fan".into(),
                rpm: 2150
            }]
        );
    }

    #[test]
    fn msacpi_rows_convert_tenths_of_kelvin_and_drop_placeholders() {
        let one = r#"{"InstanceName":"ACPI\\ThermalZone\\TZ00_0","CurrentTemperature":3182}"#;
        let z = parse_msacpi(one).unwrap();
        assert_eq!((z.len(), z[0].milli_celsius), (1, 45_050));
        let many = r#"[{"InstanceName":"a","CurrentTemperature":3000},{"InstanceName":"b","CurrentTemperature":0},{"x":1}]"#;
        assert_eq!(parse_msacpi(many).unwrap().len(), 1);
        assert!(parse_msacpi("garbage").is_err());
        assert_eq!(parse_msacpi(" \r\n"), Ok(vec![]));
    }

    struct Scripted(&'static str);
    impl ToolRunner for Scripted {
        fn run_tool(&self, _: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
            Ok(ToolOutput {
                ok: true,
                stdout: self.0.into(),
                error: String::new(),
            })
        }
    }

    struct FirstRefuses;
    impl ToolRunner for FirstRefuses {
        fn run_tool(&self, t: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
            if t.args.iter().any(|a| a.contains("smc")) {
                return Ok(ToolOutput {
                    ok: false,
                    stdout: String::new(),
                    error: "powermetrics: unrecognized sampler: smc".into(),
                });
            }
            Ok(ToolOutput {
                ok: true,
                stdout: "CPU Power: 700 mW\n".into(),
                error: String::new(),
            })
        }
    }

    #[test]
    fn apple_silicon_has_no_smc_sampler_so_energy_comes_from_cpu_power_and_fans_say_why() {
        let mac = SystemCounters::new(HelperHost::Macos, Box::new(FirstRefuses));
        assert!(matches!(mac.read(CounterId::CpuEnergy), Ok(CounterValue::CpuEnergy(e)) if e[0].milliwatts == Some(700)));
        let fans = mac.read(CounterId::Fans).unwrap_err().to_string();
        assert!(fans.contains("Apple silicon"), "{fans}");
        let none = SystemCounters::new(HelperHost::Macos, Box::new(Scripted("")));
        assert!(none.read(CounterId::CpuEnergy).is_err());
    }

    #[test]
    fn each_host_answers_what_it_can_and_says_why_for_the_rest() {
        let mac = SystemCounters::new(HelperHost::Macos, Box::new(Scripted("CPU Power: 10 mW\nFan: 900 rpm\n")));
        assert!(matches!(mac.read(CounterId::CpuEnergy), Ok(CounterValue::CpuEnergy(e)) if e.len() == 1));
        assert!(matches!(mac.read(CounterId::Fans), Ok(CounterValue::Fans(f)) if f[0].rpm == 900));
        assert!(matches!(mac.read(CounterId::Thermal), Err(PlatformError::Unsupported(_))));
        let win = SystemCounters::new(
            HelperHost::Windows,
            Box::new(Scripted(r#"{"InstanceName":"z","CurrentTemperature":3000}"#)),
        );
        assert!(matches!(win.read(CounterId::Thermal), Ok(CounterValue::Thermal(z)) if z[0].milli_celsius == 26_850));
        assert!(matches!(win.read(CounterId::Fans), Err(PlatformError::Unsupported(_))));
        struct NotSupported;
        impl ToolRunner for NotSupported {
            fn run_tool(&self, _: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
                Ok(ToolOutput {
                    ok: false,
                    stdout: String::new(),
                    error: "Get-CimInstance : Not supported".into(),
                })
            }
        }
        let vm = SystemCounters::new(HelperHost::Windows, Box::new(NotSupported));
        assert!(matches!(vm.read(CounterId::Thermal), Err(PlatformError::Unsupported(m)) if m.contains("thermal zones")));
        let empty = SystemCounters::new(HelperHost::Windows, Box::new(Scripted("")));
        assert!(empty.read(CounterId::Thermal).is_err());
    }

    /// DY-1 (ADR 0108, guard D): the agent asks for all three counters every 30 s; one query is one `powermetrics` run, and
    /// on Apple silicon the refused `smc` sampler is tried once, not on every query.
    #[test]
    fn one_counters_query_starts_powermetrics_once_and_remembers_the_samplers_that_work() {
        use crate::runner::Counted;
        use dyno_core::helper_counters::answer;
        use dyno_core::helper_requests::{CounterQuery, RequestClass};
        use paddock_proc::starts::assert_starts;
        let q = CounterQuery {
            ids: vec![CounterId::Thermal, CounterId::Fans, CounterId::CpuEnergy],
            class: RequestClass::User,
        };
        let intel = SystemCounters::new(HelperHost::Macos, Box::new(Counted(Scripted("CPU Power: 10 mW\nFan: 900 rpm\n"))));
        let a = assert_starts(1, || answer(&intel, &q));
        assert!(matches!(&a[0].value, CounterValue::Unavailable(m) if m.contains("thermal pressure")));
        assert!(matches!(&a[1].value, CounterValue::Fans(f) if f[0].rpm == 900));
        assert!(matches!(&a[2].value, CounterValue::CpuEnergy(e) if e[0].milliwatts == Some(10)));
        let silicon = SystemCounters::new(HelperHost::Macos, Box::new(Counted(FirstRefuses)));
        // The first query learns that `smc` is refused: the refused run and the `cpu_power` run.
        let a = assert_starts(2, || answer(&silicon, &q));
        assert!(matches!(&a[1].value, CounterValue::Unavailable(m) if m.contains("Apple silicon")));
        assert!(matches!(&a[2].value, CounterValue::CpuEnergy(e) if e[0].milliwatts == Some(700)));
        let again = assert_starts(1, || answer(&silicon, &q));
        assert_eq!(again, a, "the remembered sampler set gives the same answer");
        // A query without a powermetrics reading starts nothing.
        let thermal_only = CounterQuery {
            ids: vec![CounterId::Thermal],
            class: RequestClass::User,
        };
        assert_starts(
            paddock_proc::starts::at_most_or_none(0, "macOS answers Thermal without a tool"),
            || answer(&intel, &thermal_only),
        );
    }

    #[test]
    fn the_thermal_zones_are_read_with_the_systems_own_powershell() {
        let ran = crate::system_powershell::tests::Notes::default();
        let folder = r"D:\Win\System32";
        let counters = SystemCounters::new(HelperHost::Windows, Box::new(ran.clone())).with_system_folder(folder);
        assert!(matches!(counters.read(CounterId::Thermal), Err(PlatformError::Unsupported(_))));
        ran.are_the_systems_own(1, folder);
    }
}
