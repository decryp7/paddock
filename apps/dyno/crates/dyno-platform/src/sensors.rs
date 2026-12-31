//! System sensors common to every OS, through `sysinfo`: CPU, memory, swap, volumes, disk and network rates, uptime
//! and temperatures where sysinfo finds sensors. An OS-specific [`SensorProbe`] adds what only that OS can tell
//! (Windows performance counters, macOS memory pressure).

use crate::battery::BatteryReader;
use dyno_core::metrics::{derive_pressure, CpuSample, DiskIo, DiskSample, MemorySample, NetworkSample, Reading, SystemSample, Temperature};
use dyno_core::per_second::{per_second, Look, NoRate};
use dyno_core::ports::{PlatformError, SystemSensors};
use dyno_core::time::Timestamp;
use std::time::{Duration, Instant};
use sysinfo::{Components, CpuRefreshKind, DiskRefreshKind, Disks, MemoryRefreshKind, Networks, System};

/// Adds OS-specific readings to a sample that the common sensors filled in.
pub trait SensorProbe: Send {
    /// Fills in or overrides readings in `sample`.
    fn enrich(&mut self, sample: &mut SystemSample);
}

/// A probe that adds nothing.
pub struct NoProbe;

impl SensorProbe for NoProbe {
    fn enrich(&mut self, _sample: &mut SystemSample) {}
}

/// Splits RAM into (used, available). On macOS sysinfo's available memory counts active, inactive and free pages, so
/// it treats memory that apps are using as free and "used" came out as only wired plus compressed (17 % where Activity
/// Monitor said 54 %); there "used" is sysinfo's used memory (app memory, wired and compressed, as Activity Monitor
/// shows) and available is what is left. Elsewhere available is the OS' own figure (`MemAvailable` on Linux, available
/// physical memory on Windows) and used is the rest.
pub(crate) fn split_memory(macos: bool, total: u64, sys_available: u64, sys_used: u64) -> (u64, u64) {
    if macos {
        let used = sys_used.min(total);
        (used, total - used)
    } else {
        let available = sys_available.min(total);
        (total - available, available)
    }
}

/// Volumes are re-listed (new USB drives) every this many ticks; between, only their space is refreshed.
const RELIST_DISKS_EVERY: u64 = 5;
/// Volume free space is refreshed at most this often.
const STORAGE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// Temperatures are read every this many ticks (on Windows each read is a WMI query).
const TEMPERATURES_EVERY: u64 = 5;
/// The battery is read every this many ticks.
const BATTERY_EVERY: u64 = 10;
/// When no temperature sensor was found, look again after this many ticks.
const RETRY_COMPONENTS_EVERY: u64 = 300;

/// The common sensors.
pub struct SysinfoSensors {
    /// Each is `None` when sysinfo could not start it (logged once): that part reads zero or empty.
    sys: Option<System>,
    disks: Option<Disks>,
    networks: Option<Networks>,
    /// What they had counted at the last look.
    interfaces: Vec<Interface>,
    components: Option<Components>,
    battery: BatteryReader,
    probe: Box<dyn SensorProbe>,
    /// Asks the system how long it runs. A test gives one that fails.
    uptime: fn() -> Result<u64, sysinfo::Error>,
    last: Option<Instant>,
    ticks: u64,
    last_storage: Option<Instant>,
    storage_refreshes: u64,
    /// When the library read the space the last time.
    storage_at: Timestamp,
    /// Capacity and free by `volumes::capacity`, read only when the space is due (the call is not free on macOS).
    space: std::collections::HashMap<String, Space>,
    temperatures: Reading<Vec<Temperature>>,
}

/// The space of one volume and when it was read.
#[derive(Clone, Copy)]
struct Space {
    total: u64,
    free: u64,
    at: Timestamp,
}

/// Keeps only the mounts in `listed` in the space map.
fn prune_space(space: &mut std::collections::HashMap<String, Space>, listed: &[String]) {
    space.retain(|mount, _| listed.contains(mount));
}

/// The reason given when no temperature sensor is visible.
pub const NO_TEMPERATURES: &str = "This computer reports no temperature sensors";
/// The reason given for fans (sysinfo reads none).
pub const NO_FANS: &str = "This computer reports no fan speeds";

impl SysinfoSensors {
    /// Sensors with an OS probe.
    pub fn new(probe: Box<dyn SensorProbe>) -> Self {
        Self::with_system(probe, System::new)
    }

    /// Sensors over a constructor of the sysinfo `System` (tests give one that fails).
    fn with_system(probe: Box<dyn SensorProbe>, make: impl FnOnce() -> Result<System, sysinfo::Error>) -> Self {
        let sys = make()
            .inspect_err(|why| log::warn!("CPU and memory readings are unavailable (sysinfo): {why}; no sample is taken"))
            .ok()
            .map(|mut sys| {
                sys.refresh_cpu_list(CpuRefreshKind::nothing());
                sys
            });
        let disks = Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage())
            .inspect_err(|why| log::warn!("the volume list is unavailable (sysinfo): {why}; no volumes are listed"))
            .ok();
        let networks = Networks::new_with_refreshed_list()
            .inspect_err(|why| log::warn!("the network interface list is unavailable (sysinfo): {why}; no interfaces are listed"))
            .ok();
        SysinfoSensors {
            sys,
            disks,
            networks,
            interfaces: Vec::new(),
            components: None,
            battery: BatteryReader::new(BATTERY_EVERY),
            probe,
            uptime: System::uptime,
            last: None,
            ticks: 0,
            last_storage: None,
            storage_refreshes: 0,
            storage_at: Timestamp(0),
            space: std::collections::HashMap::new(),
            temperatures: Reading::unavailable(NO_TEMPERATURES),
        }
    }

    /// The processors and the memory, or what the system did not tell.
    fn cpu_and_memory(&mut self) -> Result<(CpuSample, MemorySample), PlatformError> {
        let Some(sys) = self.sys.as_mut() else {
            return Err(PlatformError::Unsupported(
                "The system gives no processor load and no memory.".into(),
            ));
        };
        sys.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage().with_frequency());
        sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram().with_swap());
        let cpus = sys.cpus();
        if cpus.is_empty() {
            return Err(PlatformError::Failed("The system did not tell its processors.".into()));
        }
        if sys.total_memory() == 0 {
            return Err(PlatformError::Failed("The system did not tell its memory.".into()));
        }
        let freq = cpus.iter().map(|c| c.frequency()).sum::<u64>() / cpus.len() as u64;
        let cpu = CpuSample {
            total: clamp_pct(sys.global_cpu_usage()),
            per_core: cpus.iter().map(|c| clamp_pct(c.usage())).collect(),
            frequency_mhz: u32::try_from(freq).unwrap_or(0),
            base_frequency_mhz: 0,
            core_kinds: Vec::new(),
            core_frequency_mhz: cpus.iter().map(|c| u32::try_from(c.frequency()).unwrap_or(0)).collect(),
        };
        let (used, available) = split_memory(
            cfg!(target_os = "macos"),
            sys.total_memory(),
            sys.available_memory(),
            sys.used_memory(),
        );
        let mut memory = MemorySample {
            total: sys.total_memory(),
            used,
            available,
            commit: Reading::unavailable("Commit charge is a Windows measure"),
            swap_used: sys.used_swap(),
            swap_total: sys.total_swap(),
            pressure: Reading::unavailable("Not measured"),
        };
        memory.pressure = Reading::Available(derive_pressure(&memory));
        Ok((cpu, memory))
    }

    /// What the common part knows of the disks' activity: nothing. sysinfo counts for each volume, and on a Mac the volumes of one drive all
    /// have the counters of the drive, so their sum is too much. Each probe asks its system for the drives.
    fn disk_io() -> DiskIo {
        DiskIo {
            rates: Reading::unavailable("This OS reports no disk traffic"),
            queue: Reading::unavailable("This OS reports no disk queue length"),
            busy: Reading::unavailable("This OS reports no disk busy time"),
        }
    }

    /// The volumes and their space.
    fn disks(&mut self, now: Timestamp) -> Vec<DiskSample> {
        // Free space is polled rarely: calling the OS' volume-space API often can stall Finder on macOS (an iStat Menus
        // lesson).
        let storage_due = self.last_storage.is_none_or(|t| t.elapsed() >= STORAGE_EVERY);
        if storage_due {
            self.last_storage = Some(Instant::now());
            self.storage_at = now;
        }
        // New volumes (a USB drive) are looked for on every fifth space refresh.
        let relist = storage_due && self.storage_refreshes.is_multiple_of(RELIST_DISKS_EVERY);
        if storage_due {
            self.storage_refreshes += 1;
        }
        let mut seen = Vec::new();
        let mut out = Vec::new();
        let listed: &[sysinfo::Disk] = match self.disks.as_mut() {
            Some(disks) => {
                if storage_due {
                    disks.refresh_specifics(relist, DiskRefreshKind::nothing().with_storage());
                }
                disks
            }
            None => &[],
        };
        for d in listed {
            let mount = d.mount_point().to_string_lossy().into_owned();
            if seen.contains(&mount) {
                continue;
            }
            seen.push(mount.clone());
            let name = volume_name(&mount, &d.name().to_string_lossy());
            // One definition of free for the tray, the dashboard and the disk map (rule 55): `volumes::space`.
            // A network mount is not asked here (the call can block as long as the server is gone): sysinfo's figures stand.
            let local = dyno_core::disk::volume::network_protocol(&d.file_system().to_string_lossy()).is_none();
            if storage_due && local {
                if let Some((total, free)) = crate::volumes::capacity(&mount) {
                    self.space.insert(mount.clone(), Space { total, free, at: now });
                }
            }
            let Space { total, free, at: read_at } = self.space.get(&mount).copied().unwrap_or(Space {
                total: d.total_space(),
                free: d.available_space().min(d.total_space()),
                at: self.storage_at,
            });
            out.push(DiskSample {
                id: mount.clone(),
                name,
                mount,
                total,
                free,
                removable: d.is_removable(),
                read_at,
            });
        }
        // A volume that is no longer listed (an unplugged drive) does not stay in the map for the life of the agent.
        prune_space(&mut self.space, &seen);
        out
    }

    /// What each interface received and sent since the last look; nothing without a look before.
    fn network(&mut self, passed: Option<Duration>) -> Reading<Vec<NetworkSample>> {
        let Some(networks) = self.networks.as_mut() else {
            return Reading::unavailable("The system does not tell its network interfaces");
        };
        networks.refresh(true);
        let counted = networks.iter().map(|(name, n)| Interface {
            name: name.to_string_lossy().into_owned(),
            received: n.total_received(),
            sent: n.total_transmitted(),
        });
        rates_since(&mut self.interfaces, counted.collect(), is_of_the_person, passed)
    }

    fn temperatures(&mut self) -> Reading<Vec<Temperature>> {
        let due = self.ticks.is_multiple_of(TEMPERATURES_EVERY);
        let retry = self.ticks.is_multiple_of(RETRY_COMPONENTS_EVERY);
        if !due {
            return self.temperatures.clone();
        }
        match &mut self.components {
            Some(c) => c.refresh(false),
            None if retry => {
                self.components = Components::new_with_refreshed_list()
                    .inspect_err(|why| log::warn!("the temperature sensor list is unavailable (sysinfo): {why}; retried later"))
                    .ok();
            }
            None => {}
        }
        let temps: Vec<Temperature> = self
            .components
            .iter()
            .flat_map(|c| c.iter())
            .filter_map(|c| {
                let t = c.temperature().filter(|t| t.is_finite() && *t > -50.0 && *t < 200.0)?;
                Some(Temperature {
                    label: c.label().to_string(),
                    celsius: t,
                    critical: c.critical().filter(|v| v.is_finite() && *v > 0.0),
                })
            })
            .collect();
        if temps.is_empty() {
            if retry {
                // Nothing found: drop the (possibly WMI-backed) list until the next retry.
                self.components = None;
            }
            self.temperatures = Reading::unavailable(NO_TEMPERATURES);
        } else {
            self.temperatures = Reading::Available(temps);
        }
        self.temperatures.clone()
    }
}

impl SystemSensors for SysinfoSensors {
    fn sample(&mut self, now: Timestamp) -> Result<SystemSample, PlatformError> {
        let (began, network, slow) = one_look(
            self,
            self.last,
            |_| Instant::now(),
            Self::network,
            |s| s.cpu_and_memory().map(|read| (read, s.disks(now))),
        );
        self.last = Some(began);
        let ((cpu, memory), disks) = slow?;
        let temperatures = self.temperatures();
        let mut sample = SystemSample {
            at: now,
            cpu,
            memory,
            disks,
            disk_io: Self::disk_io(),
            network,
            gpu: Reading::unavailable("This OS reports no GPU load"),
            battery: self.battery.read(),
            temperatures,
            fans: Reading::unavailable(NO_FANS),
            uptime_secs: Reading::from_result((self.uptime)().map_err(|why| format!("The system did not say how long it runs ({why})"))),
        };
        self.probe.enrich(&mut sample);
        self.ticks = self.ticks.wrapping_add(1);
        Ok(sample)
    }
}

/// One sample in its order. The counters that become rates over the time since the last sample come right after the moment is taken:
/// asking a sleeping drive for its space can take seconds, and what came in them would count as traffic of this look.
fn one_look<S, C, D>(
    source: &mut S,
    last: Option<Instant>,
    clock: impl Fn(&S) -> Instant,
    counters: impl FnOnce(&mut S, Option<Duration>) -> C,
    slow: impl FnOnce(&mut S) -> D,
) -> (Instant, C, D) {
    let began = clock(source);
    let counters = counters(source, last.map(|last| began.duration_since(last)));
    (began, counters, slow(source))
}

/// What one network interface has counted since the system knows it.
struct Interface {
    name: String,
    received: u64,
    sent: u64,
}

/// On Linux the loopback and the plumbing of containers don't count.
fn is_of_the_person(interface: &str) -> bool {
    !(cfg!(target_os = "linux") && crate::parse::linux_proc::is_virtual_interface(interface))
}

/// The rates of the interfaces that `counts` and that have carried something, and `before` becomes this look. They are chosen before the
/// rates are made: one that has none yet is not the same as no interface.
fn rates_since(
    before: &mut Vec<Interface>,
    mut now: Vec<Interface>,
    counts: impl Fn(&str) -> bool,
    passed: Option<Duration>,
) -> Reading<Vec<NetworkSample>> {
    now.retain(|n| counts(&n.name) && (n.received > 0 || n.sent > 0));
    let last = std::mem::replace(before, now);
    let Some(passed) = passed else {
        return Reading::unavailable(NoRate::First.to_string());
    };
    let rates = network_rates(&last, before, passed);
    if rates.is_empty() && !before.is_empty() {
        return Reading::unavailable(NoRate::First.to_string());
    }
    Reading::Available(rates)
}

/// By name. An interface that is new or began to count again is in the list from the next look on.
fn network_rates(before: &[Interface], now: &[Interface], passed: Duration) -> Vec<NetworkSample> {
    let look = |n: &'_ Interface| [n.received as f64, n.sent as f64];
    let rates = now.iter().filter_map(|n| {
        let old = before.iter().find(|old| old.name == n.name);
        let old = old.map(|old| Look {
            of: &old.name,
            counts: look(old),
        });
        // conformance: dropped-error — the next look has its rate
        let [rx_bps, tx_bps] = per_second(
            old,
            Look {
                of: &n.name,
                counts: look(n),
            },
            passed,
        )
        .ok()?;
        let name = n.name.clone();
        Some(NetworkSample { name, rx_bps, tx_bps })
    });
    let mut rates: Vec<NetworkSample> = rates.collect();
    rates.sort_by(|a, b| a.name.cmp(&b.name));
    rates
}

/// A percentage kept in 0–100 (NaN → 0).
pub(crate) fn clamp_pct(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// A display name for a volume: "C:" for a Windows drive, else the volume label or the mount point.
fn volume_name(mount: &str, label: &str) -> String {
    let b = mount.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        return mount[..2].to_ascii_uppercase();
    }
    if !label.is_empty() {
        return label.to_string();
    }
    mount.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 bytes come each second, and at the second look a drive has to wake up first.
    #[test]
    fn a_slow_disk_changes_no_rate() {
        struct Source {
            now: Instant,
            came: u64,
            read: u64,
        }
        let pass = |s: &mut Source, secs: u64| {
            // clock: data — time on the made-up source
            s.now += Duration::from_secs(secs);
            s.came += 100 * secs;
        };
        let begin = Instant::now();
        let mut source = Source {
            now: begin,
            came: 0,
            read: 0,
        };
        let mut last = None;
        let mut rates = Vec::new();
        for disk_takes in [0, 8, 0] {
            let counters = |s: &mut Source, passed: Option<Duration>| {
                let grew = s.came - std::mem::replace(&mut s.read, s.came);
                passed.map(|passed| grew / passed.as_secs())
            };
            let (began, seen, ()) = one_look(&mut source, last, |s| s.now, counters, |s| pass(s, disk_takes));
            last = Some(began);
            rates.push(seen);
            pass(&mut source, 2);
        }
        assert_eq!(rates, [None, Some(100), Some(100)]);
    }

    #[test]
    fn an_interface_that_came_is_not_told_with_all_it_did_before() {
        let of = |name: &str, received, sent| Interface {
            name: name.into(),
            received,
            sent,
        };
        let before = [of("wifi", 1_000, 100), of("restarted", 900, 900)];
        let now = [of("wifi", 1_200, 140), of("vpn", 6_000_000_000, 1), of("restarted", 5, 5)];
        let rates = network_rates(&before, &now, Duration::from_secs(2));
        let rates: Vec<_> = rates.iter().map(|n| (n.name.as_str(), n.rx_bps, n.tx_bps)).collect();
        assert_eq!(rates, [("wifi", 100.0, 20.0)]);
    }

    /// The first look at the only network since it came: the loopback has a rate already, and that is no answer.
    #[test]
    fn a_network_that_just_came_is_not_offline() {
        let of = |name: &str, received| Interface {
            name: name.into(),
            received,
            sent: 1,
        };
        let took = Some(Duration::from_secs(2));
        let mut before = Vec::new();
        let mut look = |now: Vec<Interface>, lo: &str| rates_since(&mut before, now, |name| name != lo, took);
        assert_eq!(
            look(vec![of("lo", 1)], "lo"),
            Reading::Available(vec![]),
            "nothing but the loopback is offline"
        );
        let came = look(vec![of("lo", 9), of("wlan0", 100)], "lo");
        assert!(
            matches!(&came, Reading::Unavailable(why) if *why == NoRate::First.to_string()),
            "{came:?}"
        );
        let second = look(vec![of("lo", 9), of("wlan0", 300)], "lo");
        let of_wlan = |all: &Vec<NetworkSample>| all.iter().map(|n| (n.name.clone(), n.rx_bps)).collect::<Vec<_>>();
        assert_eq!(second.value().map(of_wlan), Some(vec![("wlan0".into(), 100.0)]));
        assert_eq!(look(vec![of("lo", 9)], "lo"), Reading::Available(vec![]), "it went again");
    }

    #[test]
    fn the_space_map_forgets_volumes_that_are_no_longer_listed() {
        let of = |total, free| Space {
            total,
            free,
            at: Timestamp(0),
        };
        let mut space = std::collections::HashMap::from([("/".to_string(), of(10, 5)), ("/Volumes/usb".to_string(), of(20, 9))]);
        prune_space(&mut space, &["/".to_string()]);
        assert_eq!(space.keys().collect::<Vec<_>>(), ["/"]);
    }

    #[test]
    fn helpers() {
        assert_eq!(clamp_pct(f32::NAN), 0.0);
        assert_eq!(clamp_pct(150.0), 100.0);
        assert_eq!(clamp_pct(-1.0), 0.0);
        assert_eq!(volume_name("c:\\", "Windows"), "C:");
        assert_eq!(volume_name("/", "Macintosh HD"), "Macintosh HD");
        assert_eq!(volume_name("/mnt/x", ""), "/mnt/x");
    }

    struct Mark;
    impl SensorProbe for Mark {
        fn enrich(&mut self, sample: &mut SystemSample) {
            sample.fans = Reading::unavailable("probe ran");
        }
    }

    #[test]
    fn macos_used_is_app_wired_and_compressed_not_total_minus_active_free() {
        const GIB: u64 = 1 << 30;
        // The reported case: 64 GiB, sysinfo "available" 53 GiB (active + inactive + free), used memory 34.8 GiB.
        let (used, available) = split_memory(true, 64 * GIB, 53 * GIB, 35 * GIB);
        assert_eq!((used, available), (35 * GIB, 29 * GIB));
        // Other OSs keep total minus the OS' available figure, and nothing exceeds the total.
        assert_eq!(split_memory(false, 64 * GIB, 53 * GIB, 35 * GIB), (11 * GIB, 53 * GIB));
        assert_eq!(split_memory(true, 8 * GIB, 0, 9 * GIB), (8 * GIB, 0));
        assert_eq!(split_memory(false, 8 * GIB, 9 * GIB, 0), (0, 8 * GIB));
    }

    #[test]
    fn a_failed_system_reading_is_no_sample_and_not_a_calm_zero() {
        let mut s = SysinfoSensors::with_system(Box::new(NoProbe), || Err(sysinfo::Error::Unsupported));
        let refused = s.sample(Timestamp(1)).expect_err("a load of 0 would look measured");
        assert_eq!(refused.to_string(), "The system gives no processor load and no memory.");
        let mut ok = SysinfoSensors::with_system(Box::new(NoProbe), System::new);
        assert!(ok.sample(Timestamp(1)).unwrap().memory.pressure.value().is_some());
    }

    #[test]
    fn a_system_that_does_not_say_how_long_it_runs_was_not_started_just_now() {
        let mut s = SysinfoSensors::new(Box::new(NoProbe));
        s.uptime = || Err(sysinfo::Error::Unsupported);
        let sample = s.sample(Timestamp(1)).unwrap();
        let why = sample.uptime_secs.unavailable_reason().expect("no number");
        assert!(why.starts_with("The system did not say how long it runs ("), "{why}");
    }

    #[test]
    fn samples_this_machine() {
        let mut s = SysinfoSensors::new(Box::new(Mark));
        let first = s.sample(Timestamp(1)).unwrap();
        // clock: data — the time between two readings
        std::thread::sleep(std::time::Duration::from_millis(250));
        let second = s.sample(Timestamp(2)).unwrap();
        assert_eq!(second.at, Timestamp(2));
        assert!(!second.cpu.per_core.is_empty());
        assert!(second.cpu.total >= 0.0 && second.cpu.total <= 100.0);
        assert!(second.memory.total > 0 && second.memory.used <= second.memory.total);
        assert!(second.memory.pressure.value().is_some());
        assert!(!second.disks.is_empty(), "no volumes found");
        assert!(second.disks.iter().all(|d| d.free <= d.total));
        assert!(
            first.disk_io.rates.value().is_none() && first.network.value().is_none(),
            "one count is no rate"
        );
        if let Reading::Available(all) = &second.network {
            assert!(all.iter().all(|n| is_of_the_person(&n.name)), "{all:?}");
        }
        assert_eq!(second.fans, Reading::unavailable("probe ran"));
        assert!(second.uptime_secs.value().is_some_and(|secs| *secs > 0));
        let mut quiet = SysinfoSensors::new(Box::new(NoProbe));
        assert_eq!(quiet.sample(Timestamp(0)).unwrap().fans, Reading::unavailable(NO_FANS));
    }
}
