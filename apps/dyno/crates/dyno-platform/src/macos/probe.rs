//! The macOS sensor probe: kernel memory-pressure level, GPU load from IOKit's accelerator statistics (read through
//! `ioreg`, every few ticks and bounded by a timeout), tidier volumes and honest reasons for what Apple does not
//! expose to an unprivileged app (disk queue, fans on Apple silicon).

use super::volumes;
use crate::parse::drives::rates_between;
use crate::parse::ioreg::parse_gpu;
use crate::parse::ioreg_disk::{busy_percent, parse_disk_counters, DiskCounters};
use crate::parse::mac_tools::pressure_from_level;
use crate::sensors::SensorProbe;
use dyno_core::metrics::{DiskRates, GpuSample, MemoryPressure, Reading, SystemSample};
use std::time::{Duration, Instant};

/// The GPU is read every this many ticks (each read starts `ioreg`).
const GPU_EVERY: u64 = 5;
/// The disks' counters are read every this many ticks when IOKit failed and each read starts `ioreg`; else at every tick.
const DISK_EVERY: u64 = 2;
/// After a failed GPU read look again only after this many ticks.
const GPU_RETRY: u64 = 60;

const MEASURING: &str = "Measuring (needs two readings)";

fn measured<T>(value: Option<T>) -> Reading<T> {
    value.map_or_else(|| Reading::unavailable(MEASURING), Reading::Available)
}

/// Probe for macOS.
pub struct MacProbe {
    ticks: u64,
    gpu: Reading<GpuSample>,
    gpu_missing_until: u64,
    mem_total: u64,
    kinds: Option<(usize, usize)>,
    disk: Option<(Instant, Vec<DiskCounters>)>,
    /// IOKit failed once: the disk statistics come from `ioreg` from then on.
    iokit_failed: bool,
    busy: Reading<f32>,
    rates: Reading<DiskRates>,
}

impl MacProbe {
    /// A probe; the first tick reads the GPU.
    pub fn new() -> Self {
        MacProbe {
            ticks: 0,
            gpu: Reading::unavailable("Not read yet"),
            gpu_missing_until: 0,
            mem_total: 0,
            kinds: None,
            disk: None,
            iokit_failed: false,
            busy: Reading::unavailable(MEASURING),
            rates: Reading::unavailable(MEASURING),
        }
    }

    /// Apple silicon (and no Intel Mac) has performance levels: `hw.perflevel0` is the faster cluster. The kernel
    /// numbers the efficiency cores first.
    fn kinds(&mut self, total: usize) -> Vec<dyno_core::metrics::CoreKind> {
        if self.kinds.is_none() {
            let p = sysctl_int("hw.perflevel0.logicalcpu").unwrap_or(0);
            let e = sysctl_int("hw.perflevel1.logicalcpu").unwrap_or(0);
            self.kinds = Some((e.max(0) as usize, p.max(0) as usize));
        }
        let (e, p) = self.kinds.unwrap_or((0, 0));
        dyno_core::metrics::kinds_from_counts(total, e, p, true)
    }

    /// The disks' cumulative counters: IOKit in process (no child process every reading); `ioreg` only when IOKit has failed,
    /// which is logged once.
    fn disk_counters(&mut self) -> Result<Vec<DiskCounters>, String> {
        if !self.iokit_failed {
            match super::iokit_disk::read_disk_counters() {
                Ok(c) => return Ok(c),
                Err(e) => {
                    log::warn!("disk statistics: IOKit failed ({e}); falling back to ioreg for the rest of this run");
                    self.iokit_failed = true;
                }
            }
        }
        let mut cmd = crate::process::command("/usr/sbin/ioreg");
        cmd.args(["-r", "-d", "1", "-w0", "-c", "IOBlockStorageDriver"]);
        crate::process::output_text(cmd, Duration::from_secs(2))
            .map_err(|e| e.to_string())
            .and_then(|t| parse_disk_counters(&t))
    }

    /// The busiest disk's busy percentage from the block-storage statistics: the growth of the disks' read and write service
    /// time over the wall time between two readings. The rates: the growth of their bytes.
    fn read_disks(&mut self) -> Reading<(Reading<f32>, Reading<DiskRates>)> {
        let now = match self.disk_counters() {
            Ok(n) => n,
            Err(e) => {
                self.disk = None;
                return Reading::unavailable(format!("Disk statistics could not be read: {e}"));
            }
        };
        if now.is_empty() {
            self.disk = None;
            return Reading::unavailable("This Mac reports no disk statistics");
        }
        let at = Instant::now();
        let (busy, rates) = self.disk.as_ref().map_or((None, None), |(then, prev)| {
            let passed = at.duration_since(*then);
            let wall = u64::try_from(passed.as_nanos()).unwrap_or(u64::MAX);
            (busy_percent(prev, &now, wall), rates_between(prev, &now, passed))
        });
        self.disk = Some((at, now));
        Reading::Available((measured(busy), measured(rates)))
    }

    fn read_gpu(&mut self) -> Reading<GpuSample> {
        let mut cmd = crate::process::command("/usr/sbin/ioreg");
        cmd.args(["-r", "-d", "1", "-w0", "-c", "IOAccelerator"]);
        let out = match crate::process::output_text(cmd, Duration::from_secs(2)) {
            Ok(t) => t,
            Err(e) => {
                self.gpu_missing_until = self.ticks + GPU_RETRY;
                return Reading::unavailable(format!("GPU statistics could not be read: {e}"));
            }
        };
        match parse_gpu(&out) {
            Some(g) => Reading::Available(GpuSample {
                name: g.name,
                utilization: g.utilization,
                memory_used: g.memory_used,
                // Unified memory shares the system's RAM.
                memory_total: if g.memory_total > 0 { g.memory_total } else { self.mem_total },
            }),
            None => {
                self.gpu_missing_until = self.ticks + GPU_RETRY;
                Reading::unavailable("This Mac reports no GPU statistics")
            }
        }
    }
}

impl Default for MacProbe {
    fn default() -> Self {
        Self::new()
    }
}

/// An integer sysctl, when the kernel has it.
pub fn sysctl_int(name: &str) -> Option<i32> {
    let cname = std::ffi::CString::new(name).ok()?;
    let mut v: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: `cname` is NUL-terminated; `v` and `size` are valid for writes of the sizes given; nothing is set.
    let r = unsafe {
        libc::sysctlbyname(
            cname.as_ptr(),
            (&mut v as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0).then_some(v)
}

/// The kernel's memory-pressure level.
pub fn memory_pressure() -> Option<MemoryPressure> {
    let name = c"kern.memorystatus_vm_pressure_level";
    let mut level: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: `name` is a valid NUL-terminated string, `level` and `size` are valid for writes of the sizes given,
    // and no new value is set (null, 0).
    let r = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut level as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0).then(|| pressure_from_level(level)).flatten()
}

impl SensorProbe for MacProbe {
    fn enrich(&mut self, sample: &mut SystemSample) {
        self.mem_total = sample.memory.total;
        if let Some(p) = memory_pressure() {
            sample.memory.pressure = Reading::Available(p);
        }
        if sample.cpu.core_kinds.is_empty() {
            sample.cpu.core_kinds = self.kinds(sample.cpu.per_core.len());
        }
        sample.memory.commit = Reading::unavailable("macOS has no commit limit: memory pressure and compression show how full it is");
        if self.ticks.is_multiple_of(GPU_EVERY) && self.ticks >= self.gpu_missing_until {
            self.gpu = self.read_gpu();
        }
        sample.gpu = self.gpu.clone();
        sample.disks = volumes::tidy(std::mem::take(&mut sample.disks));
        sample.disk_io.queue = Reading::unavailable("macOS does not report a disk queue length");
        if !self.iokit_failed || self.ticks.is_multiple_of(DISK_EVERY) {
            (self.busy, self.rates) = match self.read_disks() {
                Reading::Available(read) => read,
                Reading::Unavailable(why) => (Reading::unavailable(why.clone()), Reading::unavailable(why)),
            };
        }
        sample.disk_io.busy = self.busy.clone();
        sample.disk_io.rates = self.rates.clone();
        if sample.fans.value().is_none() {
            sample.fans = Reading::unavailable("Apple silicon Macs report no fan speeds to apps without administrator rights");
        }
        self.ticks = self.ticks.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sensors::SysinfoSensors;
    use dyno_core::ports::SystemSensors;
    use dyno_core::time::Timestamp;

    #[test]
    fn the_kernel_reports_a_pressure_level() {
        assert!(memory_pressure().is_some());
    }

    #[test]
    fn samples_this_mac_end_to_end() {
        let mut s = SysinfoSensors::new(Box::new(MacProbe::new()));
        s.sample(Timestamp(1)).unwrap();
        // clock: data — the time between two readings
        std::thread::sleep(Duration::from_millis(400));
        let x = s.sample(Timestamp(2)).unwrap();
        assert!(x.cpu.per_core.len() >= 2, "per-core CPU");
        assert!(x.memory.total > 1 << 30 && x.memory.used > 0 && x.memory.used <= x.memory.total);
        assert!(x.memory.pressure.value().is_some());
        assert!(x.memory.commit.value().is_none());
        assert!(
            x.disks.iter().any(|d| d.total > 0 && d.free <= d.total),
            "a volume with space: {:?}",
            x.disks
        );
        assert!(x
            .disks
            .iter()
            .all(|d| !d.mount.starts_with("/System/Volumes/") || d.mount.ends_with("/Data")));
        assert!(x.uptime_secs.value().is_some_and(|secs| *secs > 0));
        assert!(x.cpu.core_kinds.is_empty() || x.cpu.core_kinds.len() == x.cpu.per_core.len());
        assert_eq!(x.cpu.core_frequency_mhz.len(), x.cpu.per_core.len());
        match &x.gpu {
            Reading::Available(g) => assert!((0.0..=100.0).contains(&g.utilization) && !g.name.is_empty()),
            Reading::Unavailable(why) => assert!(!why.is_empty()),
        }
        assert!(x.disk_io.queue.value().is_none());
    }

    #[test]
    fn this_mac_reports_disk_busy_time_from_two_readings() {
        let mut p = MacProbe::new();
        let mut s = SysinfoSensors::new(Box::new(MacProbe::new()));
        let mut sample = s.sample(Timestamp(1)).unwrap();
        // Two readings of the real statistics a moment apart (the second drives the percentage).
        p.enrich(&mut sample);
        assert!(
            p.disk.as_ref().is_some_and(|(_, d)| !d.is_empty()),
            "a block-storage driver is listed"
        );
        assert!(!p.iokit_failed, "IOKit read the statistics, no ioreg fallback");
        // No wait is needed: `busy_percent` takes its wall time from the second reading's own `Instant`, which is later than the
        // first reading's (the IOKit read between them takes microseconds), so the percentage can be worked out at once.
        p.ticks = 0;
        p.enrich(&mut sample);
        let busy = sample.disk_io.busy.value().copied();
        assert!(busy.is_some_and(|b| (0.0..=100.0).contains(&b)), "busy: {:?}", sample.disk_io.busy);
        assert!(sample.disk_io.rates.value().is_some(), "rates: {:?}", sample.disk_io.rates);
    }
}
