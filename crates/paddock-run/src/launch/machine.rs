//! The machine at one moment, for a line `sample`.

use crate::machine::{LoadSource, SysLoad};
use crate::programs::{DiskAnswer, Host, Hundredths, Reading, Sample, Unread, Version};
use std::path::PathBuf;
use std::time::Instant;

/// Reads the machine again and again; each sample is about the time since the one before.
pub(super) struct Machine {
    load: SysLoad,
    cores: Option<u32>,
    before: Counts,
    /// The step's folder.
    folder: PathBuf,
}

/// The machine, as `step.start` names it.
pub(super) fn host() -> Host {
    // conformance: dropped-error — the name of the system then stands without a version
    let version = sysinfo::System::os_version().unwrap_or_default();
    // Windows says `11 (26100)`.
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '.';
    let version = version
        .split(|c| !plain(c))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let mb = SysLoad::default().memory_totals_mb().map(|m| m.total_mb);
    Host {
        os: Version::new(format!("{}-{version}", std::env::consts::OS).trim_end_matches('-')),
        cores: cores().map(u64::from).ok_or(Unread::Failed),
        memory_bytes: mb.map(|mb| mb << 20).ok_or(Unread::Failed),
    }
}

struct Counts {
    at: Instant,
    /// Busy and all processor time of the machine, where it is counted that way (Windows).
    cpu: Option<(u64, u64)>,
    /// Microseconds in which work waited for a processor.
    waited: Reading<u64>,
    /// The step's own processor time, microseconds.
    step: u64,
}

impl Counts {
    fn now(step: u64) -> Counts {
        Counts {
            at: Instant::now(),
            cpu: paddock_proc::machine_cpu(),
            waited: pressure(),
            step,
        }
    }
}

impl Machine {
    pub fn new(folder: PathBuf) -> Machine {
        Machine {
            load: SysLoad::default(),
            cores: cores(),
            before: Counts::now(0),
            folder,
        }
    }

    /// The sample since the last one; `step` is what the step's programs have used so far, `programs` and `threads` how many of them run now,
    /// `disk_answer` what [`super::disk::Disk::read`] says.
    pub fn sample(
        &mut self,
        step: u64,
        (programs, threads): (Reading<u64>, Reading<u64>),
        disk_answer: Reading<DiskAnswer>,
    ) -> Sample {
        let before = std::mem::replace(&mut self.before, Counts::now(step));
        let now = &self.before;
        let passed = now.at.duration_since(before.at).as_micros() as f64;
        let share = match (before.cpu, now.cpu) {
            (Some((busy, all)), Some((busy_now, all_now))) if all_now > all => {
                Some((busy_now.saturating_sub(busy)) as f64 / (all_now - all) as f64)
            }
            _ => self.load.idle_percent().map(|idle| 1.0 - idle / 100.0),
        };
        let busy = share
            .zip(self.cores)
            .map(|(share, cores)| share * f64::from(cores))
            .ok_or(Unread::Failed);
        let own = step.saturating_sub(before.step) as f64 / passed.max(1.0);
        let free = self.load.available_memory_mb();
        let all = paddock_proc::machine_programs();
        Sample {
            cores_busy: busy.map(hundredths),
            free_bytes: free.map(|mb| mb << 20).ok_or(Unread::Failed),
            pressure: match (before.waited, now.waited) {
                (Ok(a), Ok(b)) => {
                    let share = b.saturating_sub(a) as f64 / passed.max(1.0);
                    Ok(hundredths((share * 100.0).min(100.0)))
                }
                (_, Err(why)) | (Err(why), _) => Err(why),
            },
            other_cores: busy.map(|b| hundredths(b - own)),
            disk_free_bytes: crate::machine::disk_bytes(&self.folder)
                .map(|(free, _)| free)
                .map_err(|_| Unread::Failed),
            step_programs: programs,
            step_threads: threads,
            all_programs: all.0.ok_or(Unread::NotOffered),
            all_threads: all.1.ok_or(Unread::NotOffered),
            disk_answer,
        }
    }
}

fn hundredths(v: f64) -> Hundredths {
    // A cast from a float keeps to the type's bounds; what is below nothing is nothing.
    Hundredths((v.max(0.0) * 100.0).round() as u32)
}

/// The processors the busy share is about: all of the machine, whatever a container may use of them.
#[cfg(unix)]
fn cores() -> Option<u32> {
    // SAFETY: sysconf takes an integer and has no preconditions.
    let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    u32::try_from(n).ok().filter(|n| *n > 0)
}

/// See the Unix version.
#[cfg(not(unix))]
fn cores() -> Option<u32> {
    // conformance: dropped-error — `None` says that the system does not tell, and the line then has no number of processors
    u32::try_from(std::thread::available_parallelism().ok()?.get()).ok()
}

fn pressure() -> Reading<u64> {
    if !cfg!(target_os = "linux") {
        return Err(Unread::NotOffered);
    }
    pressure_of(std::fs::read_to_string("/proc/pressure/cpu"))
}

/// What the pressure file says, or why it says nothing.
fn pressure_of(file: std::io::Result<String>) -> Reading<u64> {
    use std::io::ErrorKind::{NotFound, PermissionDenied, Unsupported};
    match file {
        Ok(text) => waited(&text).ok_or(Unread::Failed),
        Err(e) => Err(match e.kind() {
            PermissionDenied => Unread::NotAllowed,
            // A kernel without it, or one that has it switched off.
            NotFound | Unsupported => Unread::NotOffered,
            _ => Unread::Failed,
        }),
    }
}

/// The microseconds in which some work waited, of a pressure file: `some avg10=0.00 avg60=0.00 avg300=0.00 total=1234`.
fn waited(text: &str) -> Option<u64> {
    let some = text.lines().find(|l| l.starts_with("some "))?;
    some.split_ascii_whitespace()
        .find_map(|w| w.strip_prefix("total="))?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pressure_is_the_time_in_which_some_work_waited() {
        let text = "some avg10=1.50 avg60=0.20 avg300=0.00 total=81234\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=7\n";
        assert_eq!(waited(text), Some(81_234));
        assert_eq!(waited("full avg10=0.00 total=7\n"), None);
        assert_eq!(waited("some avg10=0.00\n"), None);
    }

    #[test]
    fn a_pressure_file_that_fails_is_not_called_one_that_is_not_offered() {
        use std::io::ErrorKind;
        let said = [
            (ErrorKind::PermissionDenied, Unread::NotAllowed),
            (ErrorKind::NotFound, Unread::NotOffered),
            (ErrorKind::Unsupported, Unread::NotOffered),
            (ErrorKind::Interrupted, Unread::Failed),
        ];
        for (kind, reads) in said {
            assert_eq!(pressure_of(Err(kind.into())), Err(reads), "{kind:?}");
        }
        let text = "some avg10=0.00 avg60=0.00 avg300=0.00 total=1234\n";
        assert_eq!(pressure_of(Ok(text.into())), Ok(1234));
        assert_eq!(pressure_of(Ok("other".into())), Err(Unread::Failed));
    }

    /// Whatever this machine can say lies within what it has.
    #[test]
    fn a_sample_is_within_the_machine() {
        let mut m = Machine::new(std::env::temp_dir());
        let s = paddock_testkit::wait::wait_for("the processors' first reading", || {
            Some(m.sample(0, (Ok(2), Err(Unread::Failed)), Err(Unread::NoLook)))
                .filter(|s| s.cores_busy.is_ok())
        });
        let most = Hundredths(cores().unwrap() * 100);
        assert!(s.cores_busy.is_ok_and(|b| b <= most), "{s:?}");
        assert_eq!(s.other_cores, s.cores_busy, "the step used nothing");
        assert!(s.free_bytes.is_ok_and(|b| b > 0), "{s:?}");
        assert!(s.disk_free_bytes.is_ok_and(|b| b > 0), "{s:?}");
        assert_eq!(
            (s.step_programs, s.step_threads),
            (Ok(2), Err(Unread::Failed))
        );
        assert!(s.all_threads.is_ok_and(|n| n > 1), "{s:?}");
        let host = host();
        assert!(host.cores.is_ok_and(|n| n > 0) && host.memory_bytes.is_ok_and(|b| b > 1 << 30));
        assert!(
            host.os
                .is_some_and(|os| os.as_str().starts_with(std::env::consts::OS))
        );
        if !cfg!(target_os = "linux") {
            assert_eq!(s.pressure, Err(Unread::NotOffered));
        }
    }
}
