//! When a run that is watched is ended ([`crate::Limits::stall`]). Deciding only: the time and the readings are passed in.
//!
//! [`HangWatch`] finds a program that has stopped or that spins. Three ends stand here, so that a run has one unless it goes on printing or reading and
//! writing:
//! - the program has ended and another one holds its output;
//! - nobody could look at the program;
//! - it uses a little processor time and shows nothing else, such as one that asks a silent server again and again.
//!
//! All of them count looks, as [`HangWatch`] does: a machine that stands still uses up none of these times.

use crate::Progress;
use crate::hang::{HangWatch, Verdict};
use std::time::Duration;

/// Why a run is ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// Its time limit has run out.
    Limit,
    /// Nothing moved for this long.
    Hung(Duration),
    /// It used this much processor time and nothing else moved.
    Spins(Duration),
    /// Nobody could look at it for this long, and it printed nothing.
    Unseen(Duration),
    /// It printed nothing and read and wrote nothing for this long, whatever processor time it used.
    Silent(Duration),
    /// It has ended, and its output was held open for this long after that.
    Held(Duration),
}

/// The state of one watched run.
pub(crate) struct RunWatch {
    hang: HangWatch,
    stall: Duration,
    silent: Duration,
    /// Up to when time was counted.
    counted: Duration,
    bytes: u64,
    io_bytes: Option<u64>,
    unseen_for: Duration,
    silent_for: Duration,
    held_for: Duration,
}

impl RunWatch {
    /// A watch that starts at the time 0. `stall` is the time for a hang, for a program that can't be looked at and for an output that is
    /// held, `spin` the processor time of a spin, `silent` the last end.
    pub(crate) fn new(stall: Duration, spin: Option<Duration>, silent: Duration) -> RunWatch {
        let hang = HangWatch::new(stall, 0);
        RunWatch {
            hang: match spin {
                Some(spin) => hang.spinning_processor(spin),
                None => hang,
            },
            stall,
            silent,
            counted: Duration::ZERO,
            bytes: 0,
            io_bytes: None,
            unseen_for: Duration::ZERO,
            silent_for: Duration::ZERO,
            held_for: Duration::ZERO,
        }
    }

    /// The gap between two looks.
    pub(crate) fn sample_interval(&self) -> Duration {
        self.hang.sample_interval()
    }

    /// One look at the time `now`: whether the program has `ended`, the `bytes` it has printed so far, and what `read` says of its tree. That
    /// is asked only when nothing was printed since the last look.
    pub(crate) fn look(
        &mut self,
        now: Duration,
        ended: bool,
        bytes: u64,
        read: impl FnOnce() -> Option<Progress>,
    ) -> Option<Why> {
        let passed = now
            .saturating_sub(self.counted)
            .min(self.sample_interval() * 2);
        self.counted = now;
        if ended {
            // Whether something still comes doesn't matter: a helper that prints for ever would never end the run.
            self.held_for += passed;
            return (self.held_for >= self.stall).then_some(Why::Held(self.held_for));
        }
        let printed = bytes != self.bytes;
        self.bytes = bytes;
        let seen = if printed { None } else { read() };
        self.unseen_for = match printed || seen.is_some() {
            true => Duration::ZERO,
            false => self.unseen_for + passed,
        };
        let io = seen.map(|p| p.io_bytes);
        let moved = io.is_some() && self.io_bytes.is_some() && io != self.io_bytes;
        self.io_bytes = io.or(self.io_bytes);
        // A look that saw nothing counts here too: bytes that moved meanwhile show at the next one that sees something.
        self.silent_for = match printed || moved {
            true => Duration::ZERO,
            false => self.silent_for + passed,
        };
        match self.hang.look(passed, bytes, seen) {
            Verdict::Hung(time) => return Some(Why::Hung(time)),
            Verdict::Spinning(time) => return Some(Why::Spins(time)),
            Verdict::Alive | Verdict::NotMeasured => {}
        }
        if self.unseen_for >= self.stall {
            return Some(Why::Unseen(self.unseen_for));
        }
        (self.silent_for >= self.silent).then_some(Why::Silent(self.silent_for))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn mins(n: u64) -> Duration {
        Duration::from_secs(60 * n)
    }

    /// What is there to see of a program after so many seconds.
    struct Sight {
        ended: bool,
        bytes: u64,
        tree: Option<Progress>,
    }

    /// A program that runs and prints nothing, with this much processor time (microseconds) and these bytes read and written.
    fn quiet(cpu_micros: u64, io_bytes: u64) -> Sight {
        Sight {
            ended: false,
            bytes: 0,
            tree: Some(Progress {
                cpu_micros,
                io_bytes,
            }),
        }
    }

    fn unseen(bytes: u64) -> Sight {
        Sight {
            ended: false,
            bytes,
            tree: None,
        }
    }

    /// Looks once every `gap` seconds with the times of the product, for 8 hours at most: after how many seconds the run is ended, and why.
    fn ends(gap: u64, sight: impl Fn(u64) -> Sight) -> Option<(u64, Why)> {
        let mut watch = RunWatch::new(crate::STALL, Some(crate::SPIN), crate::run::SILENT);
        (gap..8 * 3600)
            .step_by(usize::try_from(gap).unwrap())
            .find_map(|t| {
                let Sight { ended, bytes, tree } = sight(t);
                let why = watch.look(Duration::from_secs(t), ended, bytes, || tree)?;
                Some((t, why))
            })
    }

    #[test]
    fn every_run_has_an_end_and_a_working_one_has_none() {
        let held = |bytes| Sight {
            ended: true,
            bytes,
            tree: None,
        };
        type See = Box<dyn Fn(u64) -> Sight>;
        let table: [(&str, See, Option<Why>); 14] = [
            (
                "nothing moves",
                Box::new(|_| quiet(7, 7)),
                Some(Why::Hung(mins(5))),
            ),
            (
                "one processor, nothing else",
                Box::new(|t| quiet(t * 1_000_000, 7)),
                Some(Why::Spins(mins(15))),
            ),
            // It has used 6 minutes of processor time after an hour, so it doesn't spin. Nobody knows what it does.
            (
                "a tenth of a processor",
                Box::new(|t| quiet(t * 100_000, 7)),
                Some(Why::Silent(mins(60))),
            ),
            (
                "it only asks again and again",
                Box::new(|t| quiet(t * 5_000, 7)),
                Some(Why::Silent(mins(60))),
            ),
            (
                "the same, and it can be seen every other time",
                Box::new(|t| match t % 2 {
                    0 => quiet(t * 5_000, 7),
                    _ => unseen(0),
                }),
                Some(Why::Silent(mins(60))),
            ),
            (
                "nobody can look",
                Box::new(|_| unseen(0)),
                Some(Why::Unseen(mins(5))),
            ),
            (
                "its output is held",
                Box::new(move |_| held(3)),
                Some(Why::Held(mins(5))),
            ),
            (
                "its output is held, and something still comes",
                Box::new(held),
                Some(Why::Held(mins(5))),
            ),
            (
                "it prints every 4 minutes, and nobody can look",
                Box::new(|t| unseen(t / 240)),
                None,
            ),
            (
                "it can be seen every 4 minutes, and works",
                Box::new(|t| match t % 240 {
                    0 => quiet(t, t),
                    _ => unseen(0),
                }),
                None,
            ),
            (
                "it reads every 4 minutes",
                Box::new(|t| quiet(7, t / 240)),
                None,
            ),
            (
                "a compiler that writes every 14 minutes",
                Box::new(|t| quiet(t * 1_000_000, t / 840)),
                None,
            ),
            (
                "asks a server that answers every 50 minutes",
                Box::new(|t| quiet(t * 5_000, t / 3000)),
                None,
            ),
            (
                "asks, and what it read was not seen at once",
                Box::new(|t| match t % 3000 {
                    0..100 => unseen(0),
                    _ => quiet(t * 5_000, t / 3000),
                }),
                None,
            ),
        ];
        for (what, sight, want) in table {
            let got = ends(1, sight);
            assert_eq!(
                got.map(|(_, why)| std::mem::discriminant(&why)),
                want.as_ref().map(std::mem::discriminant),
                "{what}: {got:?}"
            );
            let Some((
                at,
                Why::Hung(for_)
                | Why::Spins(for_)
                | Why::Unseen(for_)
                | Why::Silent(for_)
                | Why::Held(for_),
            )) = got
            else {
                continue;
            };
            let Some(
                Why::Hung(time)
                | Why::Spins(time)
                | Why::Unseen(time)
                | Why::Silent(time)
                | Why::Held(time),
            ) = want
            else {
                unreachable!()
            };
            // The first look only shows where the program stands.
            assert!(
                for_ >= time && at <= time.as_secs() * 2 + 3,
                "{what}: {got:?}"
            );
        }
    }

    /// A machine on which a look takes 20 s has looked 15 times after 5 minutes. A look counts for 2 s at most.
    #[test]
    fn a_machine_that_hardly_gets_to_look_ends_nothing_sooner() {
        for (what, sight) in [
            ("nothing moves", (|_| quiet(7, 7)) as fn(u64) -> Sight),
            ("nobody can look", |_| unseen(0)),
            ("its output is held", |_| Sight {
                ended: true,
                bytes: 0,
                tree: None,
            }),
        ] {
            let (quick, _) = ends(1, sight).unwrap();
            let (slow, _) = ends(20, sight).unwrap();
            assert!((299..=302).contains(&quick), "{what}: {quick} s");
            assert!((2980..=3040).contains(&slow), "{what}: {slow} s");
        }
    }

    /// Measurement 1908: with 1 s of silence, which stand-stills end a program that prints at the first look after it goes on.
    /// `late`: nobody looks meanwhile, the whole machine stood still. Else the looks go on, and only the program got nothing.
    #[test]
    fn m1908_which_stand_still_ends_a_program() {
        let ends = |stand_ms: u64, late: bool| {
            let mut watch = RunWatch::new(Duration::from_secs(1), None, crate::run::SILENT);
            let (mut now, mut bytes) = (0, 0);
            while now < 120_000 {
                now += if late && now == 250 { stand_ms } else { 250 };
                bytes += u64::from(now > 250 + stand_ms) * 10;
                let seen = Some(Progress {
                    cpu_micros: 7,
                    io_bytes: 7,
                });
                if let Some(why) = watch.look(Duration::from_millis(now), false, bytes, || seen) {
                    return Some((now, why));
                }
            }
            None
        };
        let all = [500, 900, 1000, 1250, 3000, 60_000]
            .map(|ms| (ms, ends(ms, true).is_some(), ends(ms, false).is_some()));
        println!(
            "m1908 (stand-still ms, ended when nobody looked, ended when the looks went on): {all:?}"
        );
        assert!(
            all.iter().all(|a| !a.1),
            "one late look alone ends nothing: {all:?}"
        );
        assert!(all[4].2 && !all[0].2, "{all:?}");
    }

    /// The time after its end begins at its end, however long it was quiet before.
    #[test]
    fn what_was_counted_while_it_ran_does_not_shorten_the_time_after_its_end() {
        let (at, why) = ends(1, |t| Sight {
            ended: t > 290,
            ..quiet(7, 7)
        })
        .unwrap();
        assert!(matches!(why, Why::Held(_)) && at >= 590, "{at} s, {why:?}");
    }
}
