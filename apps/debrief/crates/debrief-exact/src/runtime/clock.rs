//! The clock of the calls: the cheapest one that the system has and that runs evenly.

/// Ticks now.
#[inline(always)]
pub fn now() -> u64 {
    imp::now()
}

/// Ticks in a second.
pub fn frequency() -> i64 {
    imp::frequency().max(1)
}

#[cfg(windows)]
mod imp {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryPerformanceCounter(ticks: *mut i64) -> i32;
        fn QueryPerformanceFrequency(ticks: *mut i64) -> i32;
    }

    #[inline(always)]
    pub fn now() -> u64 {
        let mut ticks = 0;
        // Microsoft: it can't fail since Windows XP.
        let _always_right = unsafe { QueryPerformanceCounter(&mut ticks) };
        ticks as u64
    }

    pub fn frequency() -> i64 {
        let mut ticks = 0;
        // As above.
        let _always_right = unsafe { QueryPerformanceFrequency(&mut ticks) };
        ticks
    }
}

#[cfg(all(unix, target_arch = "aarch64"))]
mod imp {
    #[inline(always)]
    pub fn now() -> u64 {
        let ticks: u64;
        // SAFETY: reads the counter that every program may read.
        unsafe { std::arch::asm!("mrs {}, cntvct_el0", out(reg) ticks, options(nomem, nostack, preserves_flags)) };
        ticks
    }

    pub fn frequency() -> i64 {
        let ticks: u64;
        // SAFETY: as above.
        unsafe { std::arch::asm!("mrs {}, cntfrq_el0", out(reg) ticks, options(nomem, nostack, preserves_flags)) };
        ticks as i64
    }
}

#[cfg(all(unix, not(target_arch = "aarch64")))]
mod imp {
    use std::sync::LazyLock;
    use std::time::Instant;

    static START: LazyLock<Instant> = LazyLock::new(Instant::now);

    pub fn now() -> u64 {
        START.elapsed().as_nanos() as u64
    }

    pub fn frequency() -> i64 {
        1_000_000_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// The clock against the system's own: a wrong frequency would make every time in a report wrong.
    #[test]
    fn ticks_and_frequency_belong_together() {
        let (around, from, inside) = (Instant::now(), now(), Instant::now());
        while inside.elapsed() < Duration::from_millis(50) {
            std::hint::spin_loop();
        }
        // Our span lies between the two others, however busy the machine is.
        let (least, ticks, most) = (inside.elapsed(), now() - from, around.elapsed());
        let seconds = ticks as f64 / frequency() as f64;
        assert!(
            seconds >= least.as_secs_f64() * 0.999 && seconds <= most.as_secs_f64() * 1.001,
            "{seconds} s, not between {least:?} and {most:?}"
        );
    }
}
