//! The hardware inventory: the processor and the memory are read once (warmed on a background thread at agent start, or on the first
//! request), never in the sampling loop. The slow part (the memory slot table) runs without holding the core lock.

use crate::agent::{lock, Shared};
use crate::keeps::Keeps;
use dyno_core::inventory::{CpuInfo, DiskInfo, MemoryLayout, SystemInventory, Unavailable};
use dyno_core::metrics::Reading;
use dyno_core::process::ListOrReason;
use dyno_core::read_at::{ReadAt, Wants};
use dyno_core::read_via::ReadVia;
use std::sync::Arc;
use std::time::Duration;

/// Starts reading the inventory in the background so the first request is instant. Failure to spawn is harmless:
/// the first request reads it.
pub fn warm(shared: &Arc<Shared>) {
    in_background(shared.clone(), |s| {
        get(&s, Wants::WhatIsKept);
    });
}

/// Runs the warm-up `read` on its own thread as live work (rule 52): it holds the gate a Hardware page request waits on
/// with no deadline, so on Windows it must not stall behind busy normal threads.
fn in_background<T: Send + 'static>(state: T, read: impl FnOnce(T) + Send + 'static) {
    let _ = std::thread::Builder::new().name("dyno-inventory".into()).spawn(move || {
        dyno_platform::priority::set_current_thread(dyno_platform::priority::ThreadRole::Live);
        read(state);
    });
}

/// What doesn't change while the computer runs: the processor, and the memory with who read it.
#[derive(Clone)]
pub struct Machine {
    cpu: Reading<CpuInfo>,
    memory: Reading<MemoryLayout>,
    via: ReadVia,
}

impl crate::keeps::Readers for Machine {
    fn readers(&self) -> Vec<&ReadVia> {
        vec![&self.via]
    }
}

/// Where the machine is kept, as long as the agent runs. What could not be read is read again for the next one who asks.
pub fn keeps() -> Keeps<Machine> {
    Keeps::when(Duration::MAX, |m: &Machine| m.cpu.value().is_some() && m.memory.value().is_some())
}

/// The computer has this processor and memory from now on, as if they had been read. Only tests have it.
#[cfg(any(test, feature = "test-support"))]
pub fn has(shared: &Shared, cpu: CpuInfo, memory: MemoryLayout, via: ReadVia) {
    shared.machine.belongs_to(lock(&shared.memory).epoch());
    shared.machine.forget();
    let made = Machine {
        cpu: Reading::Available(cpu),
        memory: Reading::Available(memory),
        via,
    };
    let read = shared.machine.get(Wants::Anew, |_| Ok(made));
    assert!(read.is_ok(), "nothing was read");
}

/// The inventory. The disks are those of the newest measurement, so one that was plugged in later is among them. What the helper reads
/// (the memory slots) is read again when the helper epoch moves: the helper coming up after the first read must not leave "turn it on" on
/// the page.
pub fn get(shared: &Shared, wants: Wants) -> SystemInventory {
    let epoch = lock(&shared.memory).epoch();
    shared.machine.belongs_to(epoch);
    let read = shared.machine.get(wants, |_| {
        let (memory, via) = read_memory(shared, wants);
        Ok(Machine {
            cpu: Reading::from_result(cpu_info()),
            memory,
            via,
        })
    });
    let machine = read.map(ReadAt::into_value).unwrap_or_else(|e| Machine {
        cpu: Reading::Unavailable(e.message.clone()),
        memory: Reading::Unavailable(e.message),
        via: ReadVia::Local,
    });
    SystemInventory::new(
        os_name(),
        sysinfo::System::host_name().ok(),
        machine.cpu,
        machine.memory,
        disks(shared, FIRST_MEASUREMENT),
    )
    .with_memory_via(machine.via)
}

/// So many tenths of a second a question waits for the first measurement.
const FIRST_MEASUREMENT: u32 = 30;

/// The disks of the newest measurement. Right after the start it waits a moment for the first one.
fn disks(shared: &Shared, tenths: u32) -> ListOrReason<DiskInfo> {
    for _ in 0..=tenths {
        if let Some(sample) = lock(&shared.core).recent.back() {
            let disks = sample.disks.iter().map(|d| DiskInfo {
                name: d.name.clone(),
                total_bytes: d.total,
                removable: d.removable,
            });
            return ListOrReason::Items {
                items: disks.collect(),
                truncated: false,
            };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    ListOrReason::Unavailable("Dyno has not measured the disks yet. Try again in a moment.".into())
}

/// The memory layout and who read it: the helper first, then this computer.
fn read_memory(shared: &Shared, wants: Wants) -> (Reading<MemoryLayout>, ReadVia) {
    let measured = lock(&shared.core).recent.back().map_or(0, |s| s.memory.total);
    let total = if measured > 0 { Ok(measured) } else { os_total_memory() };
    let mut seam = lock(&shared.memory);
    // A person wants to know it now, so a helper that was left alone after a failure is asked too.
    if wants == Wants::Anew {
        seam.retry_now();
    }
    seam.reading_mut().set_total(total.as_ref().copied().unwrap_or(0));
    let got = seam.read();
    let layout = match got.value {
        Reading::Available(l) => l,
        Reading::Unavailable(reason) => MemoryLayout::TotalOnly {
            total: total.as_ref().copied().unwrap_or(0),
            reason: Unavailable::failed(reason),
        },
    };
    // The slots bring a total of their own. The other two only hand on the one from above.
    match (&layout, total) {
        (MemoryLayout::Unified { total: 0, .. } | MemoryLayout::TotalOnly { total: 0, .. }, total) => {
            let why = total.err().unwrap_or_else(|| "The system says that there is no memory.".into());
            (Reading::Unavailable(why), got.via)
        }
        _ => (Reading::Available(layout), got.via),
    }
}

fn os_name() -> String {
    sysinfo::System::long_os_version()
        .or_else(|_| sysinfo::System::name())
        .unwrap_or_else(|_| "Unknown OS".into())
}

fn os_total_memory() -> Result<u64, String> {
    let mut sys = sysinfo::System::new().map_err(|why| format!("The system did not say how much memory there is: {why}"))?;
    sys.refresh_memory();
    Ok(sys.total_memory())
}

fn cpu_info() -> Result<CpuInfo, String> {
    let mut sys = sysinfo::System::new().map_err(|why| format!("The system did not say which processor this is: {why}"))?;
    sys.refresh_cpu_all();
    let cpus = sys.cpus();
    let first = cpus.first().ok_or("The system named no processor.")?;
    Ok(CpuInfo {
        name: first.brand().trim().to_string(),
        physical_cores: sysinfo::System::physical_core_count().ok().and_then(|n| u32::try_from(n).ok()),
        logical_cores: cpus.len() as u32,
        frequency_mhz: u32::try_from(first.frequency()).ok().filter(|mhz| *mhz > 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_platform::fake::{quiet_sample, Fake};

    /// One that was plugged in later is among them, and before the first measurement nobody says that there is none.
    #[test]
    fn the_disks_are_those_of_now_and_not_none_before_the_first_look() {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let dirs = crate::paths::Dirs::at(tmp.path().join("data"));
        let (shared, _sensors, _processes) = Shared::build(dirs, fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        assert!(matches!(disks(&shared, 0), ListOrReason::Unavailable(_)));
        let mut sample = quiet_sample(dyno_core::time::Timestamp(1));
        let mut named = |names: &[&str]| {
            let disk = |name: &&str| dyno_core::metrics::DiskSample {
                id: (*name).into(),
                name: (*name).into(),
                mount: "/".into(),
                total: 10,
                free: 5,
                removable: false,
                read_at: dyno_core::time::Timestamp(1),
            };
            sample.disks = names.iter().map(disk).collect();
            lock(&shared.core).recent.push_back(sample.clone());
            let ListOrReason::Items { items, .. } = disks(&shared, 0) else {
                panic!("it was measured")
            };
            items.into_iter().map(|d| d.name).collect::<Vec<_>>()
        };
        assert_eq!(named(&["system"]), ["system"]);
        assert_eq!(named(&["system", "stick"]), ["system", "stick"]);
    }

    /// The helper was silent, so it is left alone for a while. That is for readings of the agent's own; a person who reads again wants it asked.
    #[test]
    fn read_again_asks_a_helper_that_was_left_alone_for_the_memory() {
        use crate::helper_first::testkit::{centre, port, Net};
        use crate::helper_first::HelperFirst;
        use crate::helper_link::TransportError;
        use crate::helper_readers::memory::MemoryModules;
        use dyno_core::helper::HelperHost;
        use dyno_core::helper_wire::HelperReply;
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let dirs = crate::paths::Dirs::at(tmp.path().join("data"));
        let (shared, _sensors, _processes) = Shared::build(dirs, fake.platform(), Box::new(fake.clone()), Box::new(|_| Ok(()))).unwrap();
        let only = |total| MemoryLayout::TotalOnly {
            total,
            reason: Unavailable::failed("no table"),
        };
        for (wants, wanted) in [(Wants::WhatIsKept, false), (Wants::Anew, true)] {
            let script = vec![Err(TransportError::Silent("late".into())), Ok(HelperReply::Memory(only(8)))];
            let (net, clock) = (Net::new(true, script), paddock_jobs::time::FakeClock::new());
            *lock(&shared.memory) = HelperFirst::new(MemoryModules::new(HelperHost::Linux, Box::new(only)), port(&centre(&net, &clock)));
            assert_ne!(read_memory(&shared, Wants::WhatIsKept).1, ReadVia::Helper, "it is silent");
            assert_eq!(read_memory(&shared, wants).1 == ReadVia::Helper, wanted, "{wants:?}");
        }
    }

    /// The helper was busy once. The next one who asks gets another try, not that answer for as long as the agent runs.
    #[test]
    fn a_helper_that_was_late_once_is_asked_again() {
        let machine = |via| Machine {
            cpu: Reading::Available(CpuInfo {
                name: "made up".into(),
                physical_cores: None,
                logical_cores: 1,
                frequency_mhz: None,
            }),
            memory: Reading::Available(MemoryLayout::TotalOnly {
                total: 1,
                reason: Unavailable::failed("late"),
            }),
            via,
        };
        for (first, wanted) in [(ReadVia::retry("late"), 2), (ReadVia::needs_admin("off"), 1), (ReadVia::Helper, 1)] {
            let (keeps, mut reads) = (keeps(), 0);
            for _ in 0..2 {
                let read = keeps.get(Wants::WhatIsKept, |_| {
                    reads += 1;
                    Ok(machine(first.clone()))
                });
                assert!(read.is_ok());
            }
            assert_eq!(reads, wanted, "{first:?}");
        }
    }

    /// Rule 52 (coordinator re-review, 2026-10-30): the warm-up holds the gate a Hardware page request waits on, so it runs
    /// as live work.
    #[test]
    fn the_warm_up_runs_as_live_work() {
        let (tx, rx) = std::sync::mpsc::channel();
        super::in_background(tx, |tx| {
            let _ = tx.send(dyno_platform::priority::current_role());
        });
        let role = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the warm-up ran (a hang guard)");
        assert_eq!(role, Some(dyno_platform::priority::ThreadRole::Live));
    }
}
