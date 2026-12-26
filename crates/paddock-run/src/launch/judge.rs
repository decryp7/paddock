//! What the looks at a step say of it: at work, silent, spinning, waiting for a lock, paused, or not known. Pure: what each look measured
//! comes in ([`Facts`]), a finding and the counts for the record go out. It ends nothing itself: the launcher does, and only where
//! [`Limits::ends`] says so.
//!
//! **Time that nobody saw is taken back from a silence.** A look that did not come, one that saw only a part, a machine that slept, a
//! launcher that was paused: all of them are one rule, [`HangWatch::unseen`]. So a silence is more seen than unseen, and a long pause does
//! not blind the judge for as long as it lasted.
//!
//! **At work is only what a look saw at work within the limit** ([`HangWatch::since_life`]). Whatever else happened, blind looks, a pause,
//! held output: without a sign of life for longer the answer is "not known", and one line says so.

use crate::programs::{Judge, Judged, Reading, Unread};
use paddock_proc::Progress;
use paddock_proc::hang::{HangWatch, Verdict};
use std::time::Duration;

/// When a step counts as stuck (ADR 0131). Hang detectors, never speed limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Nothing printed, no processor time used, nothing read or written for this long.
    pub silence: Duration,
    /// This much processor time, not time, with nothing printed, read or written.
    pub spin: Duration,
    /// Whether a finding ends the step (`mode = "end"` in the repository's settings) or is only reported.
    pub ends: bool,
}

impl Default for Limits {
    /// Where no settings say otherwise: twice what a good step was seen to be silent for, and then some (docs/benchmarks.md, "Longest silence
    /// of a heavy step").
    fn default() -> Limits {
        Limits {
            silence: Duration::from_secs(30 * 60),
            spin: Duration::from_secs(15 * 60),
            ends: false,
        }
    }
}

/// What the judge found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finding {
    /// Never [`Judged::Alive`]. An error: it is not known whether the step is at work.
    pub what: Reading<Judged>,
    /// The silence, or for a spin the processor time; when it is not known, the time since the last sign of life.
    pub after: Duration,
}

impl Finding {
    /// Whether it can end a step, on macOS or elsewhere. A wait for a lock and a pause are no fault of the step, and ending it helps nobody. On
    /// macOS a spin is only reported (ADR 0131).
    pub(super) fn can_end(&self, macos: bool) -> bool {
        match self.what {
            Ok(Judged::Silence) => true,
            Ok(Judged::Spin) => !macos,
            // conformance: dropped-error — not known ends nothing
            Ok(Judged::Waiting | Judged::Paused | Judged::Alive) | Err(_) => false,
        }
    }

    /// What the output of the step says of it; `ends`: it ends the step.
    pub fn text(&self, ends: bool) -> String {
        let s = self.after.as_secs_f64();
        let what = match self.what {
            // conformance: dropped-error — the text says that it is not known
            Err(_) => {
                format!("not known whether it is at work: no sign of life was seen for {s:.0} s")
            }
            Ok(Judged::Waiting) => format!("silent for {s:.0} s, waiting for a lock of cargo"),
            Ok(Judged::Paused) => format!(
                "silent for {s:.0} s, and a program of it is paused (`kill -STOP`, App Tamer, a read from a terminal it doesn't have); resume or end it"
            ),
            Ok(Judged::Spin) => {
                format!("stuck? {s:.0} s of processor time and nothing printed, read or written")
            }
            Ok(Judged::Silence | Judged::Alive) => format!(
                "stuck? nothing printed, no processor time, nothing read or written for {s:.0} s"
            ),
        };
        if ends {
            format!("{what}; the step is ended with everything it started")
        } else {
            format!("{what} (the judge only reports)")
        }
    }
}

/// Between two looks, unless a look takes so long that it needs more time between.
const LOOK: Duration = Duration::from_secs(1);
/// A look takes at most this part of the time, as long as [`MOST_WAIT`] allows it.
const LOOK_PART: u32 = 100;
/// The longest wait between two looks, however slow a look was: with a slow one the step must still be seen.
const MOST_WAIT: Duration = Duration::from_secs(10);

/// The planned wait before a look. It is made here alone, so none is longer than [`MOST_WAIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Wait(Duration);

impl Wait {
    /// Before the first look.
    pub const NONE: Wait = Wait(Duration::ZERO);

    /// After a look that took `took`.
    pub fn after(took: Duration) -> Wait {
        Wait(took.saturating_mul(LOOK_PART).clamp(LOOK, MOST_WAIT))
    }

    pub fn time(self) -> Duration {
        self.0
    }
}

/// The time since the look before.
#[derive(Debug, Clone, Copy)]
pub(super) struct Since {
    pub elapsed: Duration,
    pub wait: Wait,
}

impl Since {
    /// How many looks were due in it, this one with them.
    fn due(self) -> u64 {
        let planned = self.planned().as_millis();
        let n = self.elapsed.as_millis().saturating_add(planned / 2) / planned;
        u64::try_from(n).unwrap_or(u64::MAX).max(1)
    }

    fn planned(self) -> Duration {
        self.wait.time().max(LOOK)
    }

    /// As much of it as counts: twice the planned time. A machine that slept, or was too busy to look, was not quiet for that long.
    pub fn seen(self) -> Duration {
        self.elapsed.min(self.planned() * 2)
    }
}

/// What one look at a step brought. The launcher only measures; what it means is said by [`Judging::look`] alone.
pub(super) struct Facts {
    pub since: Since,
    /// The step's command had ended.
    pub over: bool,
    /// What the step's programs have used. `None`: the look saw only a part, and nothing of that part moved.
    pub used: Option<Progress>,
    /// The bytes the step has printed so far.
    pub output: u64,
    /// The last thing the step printed says that it waits for a lock.
    pub waits: bool,
    /// Its output cannot go on at the moment, because of us.
    pub held: bool,
    /// A program of it is paused.
    pub paused: bool,
}

/// The judge of one step.
#[derive(Debug, Clone)]
pub(super) struct Judging {
    silence: Duration,
    watch: HangWatch,
    /// The output at the last look, and whether it ended with the proof of a wait.
    output: u64,
    waits: bool,
    /// For how long nothing has moved while a program was paused.
    paused: Duration,
    due: u64,
    looks: u64,
    not_measured: u64,
    /// What was said so far. An error: that it is not known.
    found: Reading<Judged>,
}

impl Judging {
    pub fn new(limits: Limits) -> Judging {
        Judging {
            silence: limits.silence,
            watch: HangWatch::new(limits.silence, 0).spinning_processor(limits.spin),
            output: 0,
            waits: false,
            paused: Duration::ZERO,
            due: 0,
            looks: 0,
            not_measured: 0,
            found: Ok(Judged::Alive),
        }
    }

    /// Takes one look. A finding comes back once, when it is new. What was found stays, also when the step goes on: ending it would have
    /// been wrong then.
    pub fn look(&mut self, facts: &Facts) -> Option<Finding> {
        self.due = self.due.saturating_add(facts.since.due());
        if facts.over {
            // It says nothing of the step. Those that were due before it and did not come still did not.
            self.due -= 1;
            self.watch.unseen(facts.since.elapsed);
            return None;
        }
        self.looks += 1;
        let seen = facts.since.seen();
        self.watch.unseen(facts.since.elapsed.saturating_sub(seen));
        // The launcher reads the output and what it says one after the other. As long as no more is printed, a proof stays one.
        self.waits = facts.waits || (self.waits && facts.output == self.output);
        self.output = facts.output;
        let verdict = self.watch.look(seen, facts.output, facts.used);
        if verdict == Verdict::NotMeasured {
            self.not_measured += 1;
            self.watch.unseen(seen);
        } else if facts.held {
            // It cannot print, so its silence is ours.
            self.watch.excuse();
        }
        if facts.held {
            return None;
        }
        let found = self
            .judged(verdict, facts.paused)
            .map(|(what, after)| (Ok(what), after));
        let (what, after) = found.or_else(|| self.not_known())?;
        // A wait and a pause are no fault of the step, and a spin may only be reported; what comes after them can be more.
        let weight = |found| match found {
            Ok(Judged::Alive) => 0,
            // conformance: dropped-error — not known has a weight of its own
            Err(_) => 1,
            Ok(Judged::Waiting | Judged::Paused) => 2,
            Ok(Judged::Spin) => 3,
            Ok(Judged::Silence) => 4,
        };
        if weight(what) <= weight(self.found) {
            return None;
        }
        self.found = what;
        Some(Finding { what, after })
    }

    /// What `verdict` is called, and after which time.
    fn judged(&mut self, verdict: Verdict, paused: bool) -> Option<(Judged, Duration)> {
        let quiet = self.watch.quiet();
        if verdict == Verdict::NotMeasured {
            return None;
        }
        if paused && !quiet.is_zero() {
            self.paused = self.paused.saturating_add(quiet);
            self.watch.excuse();
            return (self.paused >= self.silence).then_some((Judged::Paused, self.paused));
        }
        self.paused = Duration::ZERO;
        match verdict {
            Verdict::Alive | Verdict::NotMeasured => None,
            Verdict::Hung(quiet) if self.waits => Some((Judged::Waiting, quiet)),
            Verdict::Hung(quiet) => Some((Judged::Silence, quiet)),
            Verdict::Spinning(spun) => Some((Judged::Spin, spun)),
        }
    }

    /// The longest silence that was seen; what excuses the step is none.
    pub fn longest(&self) -> Duration {
        self.watch.longest()
    }

    /// That it is not known whether the step is at work. It is said a tenth of the limit after the record knows it: a silence or a pause that
    /// was seen almost whole is found until then, and has its own word.
    fn not_known(&self) -> Option<(Reading<Judged>, Duration)> {
        let since = self.watch.since_life();
        (since > self.silence + self.silence / 10).then_some((Err(Unread::Failed), since))
    }

    /// For the record.
    pub fn end(&self) -> Judge {
        Judge {
            found: match self.found {
                Ok(found) if found != Judged::Alive => Ok(found),
                // It had ended before the first look.
                // conformance: dropped-error — the counts below say why nothing was found
                _ if self.due == 0 => Err(Unread::Gone),
                _ if self.looks == self.not_measured || self.watch.since_life() > self.silence => {
                    Err(Unread::Failed)
                }
                _ => Ok(Judged::Alive),
            },
            due: self.due,
            looks: self.looks,
            not_measured: self.not_measured,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tree::{Look, Rest, Tree};
    use super::*;
    use crate::programs::{End, Outcome, Program, Span};
    use paddock_proc::{CpuSample, IoBytes, ProcessId, StartTime, TreeRow};

    const SECOND: u64 = 1_000_000;

    /// A step that is looked at once a second for `secs`: what each second shows.
    struct Case {
        what: &'static str,
        secs: u64,
        /// Processor time so far in seconds; `None`: the look could not read it.
        cpu: fn(u64) -> Option<f64>,
        read: fn(u64) -> u64,
        output: fn(u64) -> u64,
        waits: fn(u64) -> bool,
        /// Said before what it was found to be in the end.
        first: Option<Reading<Judged>>,
        found: Result<Judged, Unread>,
    }

    const IDLE: Case = Case {
        what: "idle",
        secs: 1000,
        cpu: |_| Some(1.0),
        read: |_| 7,
        output: |_| 3,
        waits: |_| false,
        first: None,
        found: Ok(Judged::Alive),
    };

    fn row(pid: u32, parent: Option<ProcessId>, cpu: Option<f64>, read: u64) -> TreeRow {
        let id = ProcessId::new(pid, StartTime::from_micros(u64::from(pid)));
        TreeRow {
            id,
            parent,
            sample: cpu.map(|s| CpuSample {
                micros: (s * 1e6) as u64,
                started: Some(id.started()),
                stopped: None,
                waited_micros: Some(0),
                io: Some(IoBytes {
                    read,
                    ..IoBytes::default()
                }),
                threads: None,
            }),
            memory: Some(1 << 20),
            threads: Some(1),
        }
    }

    /// It comes when it is due.
    const ON_TIME: Since = Since {
        elapsed: Duration::from_secs(1),
        wait: Wait(LOOK),
    };

    const LIMITS: Limits = Limits {
        silence: Duration::from_secs(1800),
        spin: Duration::from_secs(900),
        ends: false,
    };

    /// Hands on the looks of one second.
    type Second<'a> = dyn Fn(u64, &mut dyn FnMut(Look<'_>)) + 'a;

    /// What the judge says of the looks `each` gives for the seconds up to `secs`, and the findings it said.
    fn judged(secs: u64, each: &Second<'_>) -> (Judge, Vec<Finding>) {
        judged_by(LIMITS, secs, each)
    }

    fn judged_by(limits: Limits, secs: u64, each: &Second<'_>) -> (Judge, Vec<Finding>) {
        let (end, said) = ended(limits, secs, each);
        (end.judge, said)
    }

    /// The step's whole end.
    fn ended(limits: Limits, secs: u64, each: &Second<'_>) -> (End, Vec<Finding>) {
        let name = |_: ProcessId| Some("cc".to_string());
        let listed = |_: &str| true;
        let root = row(1, None, None, 0).id;
        let step = Span::step(root, 1);
        let mut tree = Tree::new(root, step, Program::of("cc", listed), &listed, &name)
            .judged_by(Some(limits));
        let mut said = Vec::new();
        for s in 0..=secs {
            each(s, &mut |look| {
                tree.look(&look);
                said.extend(tree.take_finding());
            });
        }
        let rest = Rest {
            left: &[],
            still: &[],
            outcome: Outcome::Released,
        };
        let end: End = super::super::end_of(None, super::super::By::Itself, Duration::ZERO);
        let (end, _) = tree.finish(secs * SECOND, 0, None, &end, &rest);
        (end, said)
    }

    /// One look of second `s` over `rows`.
    fn at<'a>(s: u64, rows: &'a [TreeRow], output: u64, waits: bool) -> Look<'a> {
        Look {
            at: s * SECOND,
            since: ON_TIME,
            over: false,
            rows,
            output,
            waits,
            held: false,
            gone: &<[ProcessId]>::to_vec,
        }
    }

    #[test]
    fn a_wait_for_a_lock_never_ends_a_step_and_a_spin_does_not_on_macos() {
        for (what, elsewhere, macos) in [
            (Judged::Silence, true, true),
            (Judged::Spin, true, false),
            (Judged::Waiting, false, false),
            (Judged::Paused, false, false),
            (Judged::Alive, false, false),
        ] {
            let found = Finding {
                what: Ok(what),
                after: Duration::from_secs(1),
            };
            assert_eq!(
                (found.can_end(false), found.can_end(true)),
                (elsewhere, macos),
                "{what:?}"
            );
        }
    }

    #[test]
    fn a_step_is_judged_by_what_its_looks_show() {
        let cases = [
            Case {
                what: "idle for less than the limit",
                ..IDLE
            },
            Case {
                what: "idle for the limit",
                secs: 1900,
                found: Ok(Judged::Silence),
                ..IDLE
            },
            Case {
                what: "idle for the limit, then at work again: it would have been ended",
                secs: 4000,
                cpu: |s| Some(if s < 2000 { 1.0 } else { s as f64 }),
                output: |s| s / 2500,
                found: Ok(Judged::Silence),
                ..IDLE
            },
            Case {
                what: "a silent compile on 14 processors that reads now and then",
                secs: 5000,
                cpu: |s| Some(s as f64 * 14.0),
                read: |s| s / 600,
                ..IDLE
            },
            Case {
                what: "a silent compile on 14 processors for 14 minutes: 196 minutes of processor time",
                secs: 840,
                cpu: |s| Some(s as f64 * 14.0),
                ..IDLE
            },
            Case {
                what: "one thread that only computes",
                secs: 910,
                cpu: |s| Some(s as f64),
                found: Ok(Judged::Spin),
                ..IDLE
            },
            Case {
                what: "a slow machine gives it a quarter of a processor for 50 minutes",
                secs: 3000,
                cpu: |s| Some(s as f64 / 4.0),
                ..IDLE
            },
            Case {
                what: "prints every 20 minutes",
                secs: 9000,
                output: |s| s / 1200,
                ..IDLE
            },
            Case {
                what: "waits for cargo's lock",
                secs: 1900,
                waits: |_| true,
                found: Ok(Judged::Waiting),
                ..IDLE
            },
            Case {
                what: "the lock is free after 20 minutes, then nothing: the wait before it is no excuse",
                secs: 3100,
                output: |s| u64::from(s >= 1200),
                waits: |s| s < 1200,
                found: Ok(Judged::Silence),
                ..IDLE
            },
            Case {
                what: "it only computes, and then does nothing at all",
                secs: 3000,
                cpu: |s| Some(s.min(1000) as f64),
                first: Some(Ok(Judged::Spin)),
                found: Ok(Judged::Silence),
                ..IDLE
            },
            Case {
                what: "idle for the limit, then no look can read any more: the finding stays",
                secs: 9000,
                cpu: |s| (s < 2000).then_some(1.0),
                found: Ok(Judged::Silence),
                ..IDLE
            },
            Case {
                what: "it cannot be read for 50 minutes: what nobody saw before does not hide it",
                secs: 5000,
                first: Some(Err(Unread::Failed)),
                cpu: |s| (s >= 3000).then_some(1.0),
                found: Ok(Judged::Silence),
                ..IDLE
            },
            Case {
                what: "no look could read",
                cpu: |_| None,
                secs: 4000,
                found: Err(Unread::Failed),
                ..IDLE
            },
            Case {
                what: "most looks could not read, the others show nothing",
                cpu: |s| (s % 3 == 0).then_some(1.0),
                secs: 9000,
                found: Err(Unread::Failed),
                ..IDLE
            },
            Case {
                what: "most looks could not read, the others show work",
                cpu: |s| (s % 3 == 0).then_some(s as f64),
                read: |s| s,
                ..IDLE
            },
            Case {
                what: "most looks could not read, the others show that it only computes",
                cpu: |s| (s % 3 == 0).then_some(s as f64),
                secs: 4000,
                ..IDLE
            },
            Case {
                what: "a few looks could not read: the silence is known later",
                cpu: |s| (s % 10 != 0).then_some(1.0),
                secs: 2200,
                found: Err(Unread::Failed),
                ..IDLE
            },
            Case {
                what: "a few looks could not read, and the others show the whole limit",
                cpu: |s| (s % 10 != 0).then_some(1.0),
                secs: 2300,
                first: Some(Err(Unread::Failed)),
                found: Ok(Judged::Silence),
                ..IDLE
            },
        ];
        for c in &cases {
            let (judge, said) = judged(c.secs, &|s, look| {
                let rows = [row(1, None, (c.cpu)(s), (c.read)(s))];
                look(at(s, &rows, (c.output)(s), (c.waits)(s)));
            });
            assert_eq!(judge.found, c.found, "{}", c.what);
            assert_eq!(
                (judge.due, judge.looks),
                (c.secs + 1, c.secs + 1),
                "{}",
                c.what
            );
            let last = Some(c.found).filter(|f| *f != Ok(Judged::Alive));
            let want: Vec<_> = c.first.into_iter().chain(last).collect();
            let said: Vec<_> = said.iter().map(|f| f.what).collect();
            assert_eq!(said, want, "{}", c.what);
        }
    }

    /// A child that no look could read may be what works, so a silence of the others is none that is known. One that has ended, and that
    /// nobody reaps, is nothing to read.
    #[test]
    fn a_silence_with_a_program_that_cannot_be_read_is_not_known() {
        let root = row(1, None, Some(1.0), 7);
        let rows = [root, row(2, Some(root.id), None, 0)];
        let with = |ended: bool| {
            let gone = move |ids: &[ProcessId]| if ended { ids.to_vec() } else { Vec::new() };
            judged(1900, &|s, look| {
                look(Look {
                    gone: &gone,
                    ..at(s, &rows, 0, false)
                })
            })
        };
        let (judge, said) = with(false);
        assert_eq!((judge.found, said.len()), (Err(Unread::Failed), 0));
        assert_eq!(judge.not_measured, 1900, "the first look saw it start");
        assert_eq!(with(true).0.found, Ok(Judged::Silence));
        // What the others show is seen all the same.
        let (judge, _) = judged(1900, &|s, look| {
            let root = row(1, None, Some((s + 1) as f64), s + 1);
            let rows = [root, row(2, Some(root.id), None, 0)];
            look(Look {
                gone: &|_| Vec::new(),
                ..at(s, &rows, 0, false)
            })
        });
        assert_eq!((judge.found, judge.not_measured), (Ok(Judged::Alive), 0));
    }

    /// A look can miss a program that runs: then nobody knows whether that one worked.
    #[test]
    fn a_silence_with_a_program_that_was_missed_is_not_known() {
        let root = row(1, None, Some(1.0), 7);
        let both = [root, row(2, Some(root.id), Some(1.0), 7)];
        let with = |gone: bool| {
            let gone = move |ids: &[ProcessId]| if gone { ids.to_vec() } else { Vec::new() };
            let (judge, _) = judged(1900, &|s, look| {
                look(Look {
                    gone: &gone,
                    ..at(s, &both[..if s == 0 { 2 } else { 1 }], 0, false)
                })
            });
            (judge.found, judge.not_measured)
        };
        assert_eq!(with(false), (Err(Unread::Failed), 1900));
        assert_eq!(with(true), (Ok(Judged::Silence), 0));
    }

    /// The work of a step is seen also after a program has ended whose time nobody takes over: a cache's server that detached, `cmd &` in a
    /// shell that has ended. The most the step ever used would hide it until the step has used as much again.
    #[test]
    fn a_step_is_at_work_also_after_a_helper_without_a_parent_has_ended() {
        let helper = row(2, None, Some(7200.0), 9);
        let limits = Limits {
            silence: Duration::from_secs(300),
            ..LIMITS
        };
        let after = |works: f64| {
            let (end, _) = ended(limits, 850, &|s, look| {
                let rows = [row(1, None, Some(1.0 + s as f64 * works), 7), helper];
                look(at(s, &rows[..if s < 10 { 2 } else { 1 }], 0, false));
            });
            (end.judge.found, end.used.idle_ms, end.used.longest_quiet_ms)
        };
        assert_eq!(after(1.0), (Ok(Judged::Alive), Ok(0), Ok(0)));
        // The control: it is still, but for the look that sees the helper gone.
        let still = (Ok(Judged::Silence), Ok(849_000), Ok(840_000));
        assert_eq!(after(0.0), still);
    }

    /// Nothing of this is the step's fault: a program of it is paused, or its output cannot go on because of us.
    #[test]
    fn a_paused_step_and_one_whose_output_we_hold_are_not_stuck() {
        let paused = |mut row: TreeRow| {
            if let Some(sample) = &mut row.sample {
                sample.stopped = Some(true);
            }
            row
        };
        let root = row(1, None, Some(1.0), 7);
        let child = row(2, Some(root.id), Some(1.0), 7);
        let found = |rows: &[TreeRow], held: bool| {
            let (judge, said) = judged(1900, &|s, look| {
                look(Look {
                    held,
                    ..at(s, rows, 0, false)
                })
            });
            assert_eq!(said.len(), usize::from(judge.found.is_ok()));
            judge.found
        };
        let both = [root, child];
        assert_eq!(found(&both, false), Ok(Judged::Silence));
        assert_eq!(found(&both, true), Err(Unread::Failed), "held");
        for rows in [[paused(root), child], [root, paused(child)]] {
            assert_eq!(found(&rows, false), Ok(Judged::Paused));
        }
        // It is paused for 29 minutes and then has its whole limit again: no silence yet, and nobody saw it at work either.
        let (judge, _) = judged(3000, &|s, look| {
            look(at(
                s,
                &[if s < 1740 { paused(root) } else { root }],
                0,
                false,
            ))
        });
        assert_eq!(judge.found, Err(Unread::Failed));
        // Twice for 20 minutes, with work between them: neither is a pause of 30.
        let (judge, _) = judged(2400, &|s, look| {
            let works = row(1, None, Some(if s < 1200 { 1.0 } else { 2.0 }), 7);
            look(at(s, &[paused(works)], 0, false))
        });
        assert_eq!(judge.found, Ok(Judged::Alive));
        // One that is paused excuses a silence, and not a spin of the others.
        let (judge, _) = judged(1000, &|s, look| {
            let works = row(1, None, Some(s as f64), 7);
            look(at(s, &[works, paused(child)], 0, false))
        });
        assert_eq!(judge.found, Ok(Judged::Spin));
    }

    /// Cargo's line is the last one until more is printed, whatever the launcher read first.
    #[test]
    fn a_proof_of_a_wait_holds_until_the_next_output_is_seen() {
        let rows = [row(1, None, Some(1.0), 7)];
        let run = |more: u64| {
            let (judge, _) = judged(1900, &|s, look| {
                // It got the lock after 1700 s, and its next line is not counted yet.
                look(at(s, &rows, u64::from(s >= more), s < 1700))
            });
            judge.found
        };
        assert_eq!(run(u64::MAX), Ok(Judged::Waiting));
        assert_eq!(run(1701), Ok(Judged::Alive));
    }

    /// What the time since the look before is worth: (elapsed, planned) in milliseconds; how many looks were due, and what counts.
    #[test]
    fn the_time_between_two_looks_counts_as_far_as_it_was_planned() {
        for (elapsed, wait, due, counts, what) in [
            (0, 0, 1, 0, "the first look"),
            (1000, 1000, 1, 1000, "on time"),
            (1400, 1000, 1, 1400, "a little late"),
            (2600, 1000, 3, 2000, "one didn't come"),
            (60_000, 1000, 60, 2000, "once in a minute"),
            (10_000, 10_000, 1, 10_000, "slow looks, far apart"),
            (600_000, 10_000, 60, 20_000, "a sleep after a slow look"),
            (u64::MAX, 1000, u64::MAX / 1000 + 1, 2000, "the clock jumps"),
        ] {
            let since = Since {
                elapsed: Duration::from_millis(elapsed),
                wait: Wait(Duration::from_millis(wait)),
            };
            assert_eq!(
                (since.due(), since.seen()),
                (due, Duration::from_millis(counts)),
                "{what}"
            );
        }
        for (took, wait) in [
            (0, 1000),
            (10, 1000),
            (45, 4500),
            (300, 10_000),
            (u64::MAX, 10_000),
        ] {
            let wait = Duration::from_millis(wait);
            let took = Duration::from_millis(took);
            assert_eq!(Wait::after(took).time(), wait, "after {took:?}");
        }
    }

    /// A step that is idle from the start, looked at with these gaps in seconds: what is found, and whether the record knows it.
    #[test]
    fn a_silence_is_what_was_seen_of_it() {
        let rows = [row(1, None, Some(1.0), 7)];
        let secs = Duration::from_secs;
        // A gap of `long` seconds at each look for which `is` holds, else one that comes on time.
        let run = |looks: u64, wait: u64, long: u64, is: fn(u64) -> bool| {
            let (judge, said) = judged(looks, &|s, look| {
                let elapsed = secs(if is(s) { long } else { wait });
                look(Look {
                    since: Since {
                        elapsed,
                        wait: Wait(secs(wait)),
                    },
                    ..at(s, &rows, 0, false)
                })
            });
            let stuck = said.iter().find(|f| f.what.is_ok());
            (judge.found, stuck.map(|f| f.after))
        };
        let silent = |after: u64| (Ok(Judged::Silence), Some(secs(after)));
        for (got, want, what) in [
            (run(1800, 1, 1, |_| false), silent(1800), "on time"),
            (
                run(1799, 1, 1, |_| false),
                (Ok(Judged::Alive), None),
                "a second less",
            ),
            (
                run(180, 10, 10, |_| false),
                silent(1800),
                "each look is slow",
            ),
            (
                run(1000, 1, 2, |_| true),
                silent(1800),
                "each a second late",
            ),
            (
                run(9000, 1, 60, |_| true),
                (Err(Unread::Failed), None),
                "once in a minute",
            ),
            // Two hours asleep after 1700 s: it has its whole limit again, and not two hours of blindness.
            (
                run(3000, 1, 7200, |s| s == 1700),
                (Err(Unread::Failed), None),
                "slept",
            ),
            (
                run(3700, 1, 7200, |s| s == 1700),
                silent(1800),
                "slept, then its whole limit",
            ),
            (
                run(3000, 1, 60, |s| s == 1700),
                silent(1800),
                "a minute away",
            ),
            // One gap after a slow look is no silence of its own.
            (
                run(20, 10, 7200, |s| s == 5),
                (Err(Unread::Failed), None),
                "slept after a slow look",
            ),
        ] {
            assert_eq!(got, want, "{what}");
        }
    }

    /// The look at a step that has ended says nothing of it, and those that did not come before it still did not.
    #[test]
    fn the_look_after_the_end_is_not_judged() {
        let blind = [row(1, None, None, 0)];
        let last = |s: u64, elapsed: u64| Look {
            over: true,
            since: Since {
                elapsed: Duration::from_secs(elapsed),
                ..ON_TIME
            },
            ..at(s, &blind, 0, false)
        };
        let (judge, _) = judged(0, &|s, look| look(last(s, 0)));
        assert_eq!((judge.found, judge.looks), (Err(Unread::Gone), 0));
        let after = |elapsed: u64| {
            let (judge, _) = judged(1, &|s, look| {
                if s == 0 {
                    look(at(s, &[row(1, None, Some(0.1), 1)], 0, false));
                } else {
                    look(last(s, elapsed));
                }
            });
            (judge.found, judge.due, judge.looks)
        };
        assert_eq!(after(1), (Ok(Judged::Alive), 1, 1));
        // The launcher looked once and never again: that look counts for as long as the limit.
        assert_eq!(after(600), (Ok(Judged::Alive), 600, 1));
        assert_eq!(after(1800), (Err(Unread::Failed), 1800, 1));
        // A look after the last one sees what the launcher ended, and counts for nothing.
        let (judge, _) = judged(2, &|s, look| match s {
            0 => look(at(s, &[row(1, None, Some(0.1), 1)], 0, false)),
            1 => look(last(s, 1)),
            _ => look(at(s, &[], 0, false)),
        });
        let counts = (judge.due, judge.looks, judge.not_measured);
        assert_eq!((judge.found, counts), (Ok(Judged::Alive), (1, 1, 0)));
    }

    /// The longest silence of each of the 10,099 heavy steps that this machine's run logs hold from 15 to 24 December 2026 and that no
    /// detector ended: seconds, rounded up, and how many steps (docs/benchmarks.md, "Longest silence of a heavy step").
    const RECORDED: &str = "1:2360 2:7058 3:301 4:105 5:29 6:31 7:9 8:3 9:1 10:4 11:6 12:5 13:5 14:7 15:4 16:1 17:1 18:1 19:3 20:2 \
        21:3 22:2 24:1 25:3 27:2 28:2 29:3 30:3 31:2 32:1 33:2 34:1 35:2 37:2 38:4 39:2 40:3 41:1 42:2 43:1 44:2 \
        45:2 47:3 48:3 49:2 51:2 53:2 54:1 57:2 58:1 59:1 60:3 61:1 62:3 63:1 64:1 65:1 68:1 69:2 71:1 72:2 73:3 \
        75:2 77:1 78:1 82:1 83:1 84:1 86:1 90:1 91:1 93:2 94:1 95:1 101:1 102:1 106:1 110:1 114:1 115:2 116:1 \
        122:1 126:1 128:2 130:1 133:1 136:1 141:2 143:1 152:1 156:1 157:1 159:2 160:1 162:2 168:1 177:1 179:1 \
        180:1 182:1 184:1 185:1 187:1 197:1 200:1 205:1 206:1 224:1 231:1 234:1 240:1 242:1 243:1 252:1 271:1 \
        281:1 287:1 289:1 292:1 307:1 316:1 321:1 332:1 333:1 352:1 355:1 392:1 394:1 421:1 513:1 629:1 688:1 \
        721:1 744:1 750:1 865:1";

    /// How many of the recorded steps a limit of `minutes` would have called stuck.
    fn stuck(minutes: u64) -> u64 {
        let limits = Limits {
            silence: Duration::from_secs(minutes * 60),
            ..LIMITS
        };
        let of = |silence: u64| {
            let mut judge = Judging::new(limits);
            for look in 0..=silence + 1 {
                judge.look(&Facts {
                    since: ON_TIME,
                    over: false,
                    used: Some(Progress::default()),
                    output: 1 + u64::from(look > silence),
                    waits: false,
                    held: false,
                    paused: false,
                });
            }
            u64::from(judge.end().found != Ok(Judged::Alive))
        };
        RECORDED
            .split(' ')
            .map(|step| {
                let (silence, steps) = step.split_once(':').unwrap();
                of(silence.parse().unwrap()) * steps.parse::<u64>().unwrap()
            })
            .sum()
    }

    /// "Alive" is what a look saw within the limit, whatever kept the later ones from seeing it. With the limits of 30 minutes: how long the
    /// step runs, what each second shows (processor time, paused, held output), what is found, and the lines about it.
    #[test]
    fn a_step_is_alive_only_when_a_look_saw_it_so_within_the_limit() {
        type Seen = (Option<f64>, bool, bool);
        type Row = (
            &'static str,
            u64,
            fn(u64) -> Seen,
            Reading<Judged>,
            &'static [Reading<Judged>],
        );
        const HOUR: u64 = 3600;
        const UNKNOWN: Reading<Judged> = Err(Unread::Failed);
        let rows: &[Row] = &[
            (
                "it works all the time, and a program of it is paused",
                10 * HOUR,
                |s| (Some(s as f64 / 100.0), true, false),
                Ok(Judged::Alive),
                &[],
            ),
            (
                "it works for 3 hours, then cannot be read for 29 minutes",
                3 * HOUR + 1740,
                |s| ((s < 3 * HOUR).then_some(s as f64 / 100.0), false, false),
                Ok(Judged::Alive),
                &[],
            ),
            (
                "it works for 3 hours, then cannot be read for nearly as long",
                6 * HOUR - 600,
                |s| ((s < 3 * HOUR).then_some(s as f64 / 100.0), false, false),
                UNKNOWN,
                &[UNKNOWN],
            ),
            (
                "no look could read anything of it in its 10 minutes",
                600,
                |_| (None, false, false),
                UNKNOWN,
                &[],
            ),
            (
                "still from the start, and 4 of 10 looks cannot read",
                2 * HOUR,
                |s| ((s % 10 < 6).then_some(1.0), false, false),
                UNKNOWN,
                &[UNKNOWN],
            ),
            (
                "still, and paused at each second look",
                10 * HOUR,
                |s| (Some(1.0), s % 2 == 0, false),
                UNKNOWN,
                &[UNKNOWN],
            ),
            (
                "still while its output is held: a line about it could not be read",
                10 * HOUR,
                |_| (Some(1.0), false, true),
                UNKNOWN,
                &[],
            ),
            (
                "still while its output is held, and then it goes on",
                2 * HOUR,
                |s| {
                    (
                        Some(1.0 + s.saturating_sub(HOUR) as f64 / 100.0),
                        false,
                        s <= HOUR,
                    )
                },
                Ok(Judged::Alive),
                &[],
            ),
            (
                "not seen for an hour, and then at work",
                2 * HOUR,
                |s| {
                    (
                        (!(9..=HOUR).contains(&s)).then_some(s as f64 / 100.0),
                        false,
                        false,
                    )
                },
                Ok(Judged::Alive),
                &[UNKNOWN],
            ),
        ];
        for (what, secs, shows, found, lines) in rows {
            let (judge, said) = judged(*secs, &|s, look| {
                let (cpu, paused, held) = shows(s);
                let mut row = row(1, None, cpu, 7);
                if let Some(sample) = &mut row.sample {
                    sample.stopped = Some(paused);
                }
                look(Look {
                    held,
                    ..at(s, &[row], 0, false)
                });
            });
            let after = said.iter().map(|f| f.after.as_secs());
            assert!(after.eq(lines.iter().map(|_| 1981)), "33 minutes: {what}");
            let said: Vec<_> = said.iter().map(|f| f.what).collect();
            assert_eq!((judge.found, &said[..]), (*found, *lines), "{what}");
        }
    }

    /// A made-up program below a step, in seconds: when it starts, how long it works, how long it is still after that, and whether the step
    /// takes its time over at its end (or nobody does).
    type Made = (u64, u64, u64, bool);

    /// All there is to see of a step with `programs` in second `s`.
    fn made_rows(programs: &[Made], s: u64) -> Vec<TreeRow> {
        let root = row(1, None, Some(1.0), 7);
        let mut rows = vec![root];
        for (pid, &(from, works, still, taken_over)) in (2..).zip(programs) {
            let end = from + works + still;
            if (from..=end).contains(&s) {
                let parent = taken_over.then_some(root.id);
                let used = (s - from).min(works);
                rows.push(row(pid, parent, Some(used as f64), 0));
            } else if s > end && taken_over {
                let sample = rows[0].sample.as_mut().unwrap();
                sample.waited_micros = sample.waited_micros.map(|w| w + works * SECOND);
            }
        }
        rows
    }

    /// The last second up to `now` in which one of `programs` started, worked or ended.
    fn last_life(programs: &[Made], now: u64) -> u64 {
        let of = |&(from, works, still, _): &Made| {
            let end = from + works + still + 1;
            let worked = (from <= now).then_some((from + works).min(now));
            worked.max((end <= now).then_some(end))
        };
        programs.iter().filter_map(of).max().unwrap_or(0)
    }

    proptest::proptest! {
        /// Steps made up at random, whose looks do not come, miss a program, cannot read one or find one paused. None is called alive that
        /// did nothing for longer than the limit, counted from the first look after it that saw everything: what happens while nobody
        /// looks is seen that much later.
        #[test]
        fn no_step_is_called_alive_that_did_nothing_for_the_limit(
            programs in proptest::collection::vec((0u64..250, 0u64..120, 0u64..60, proptest::bool::ANY), 0..4),
            looks in proptest::collection::vec(0u8..=255, 301),
            good in 0u8..=255,
        ) {
            const LAST: u64 = 300;
            // clock: data — the seconds are made up
            let limits = Limits { silence: Duration::from_secs(60), ..LIMITS };
            // `None`: a good look.
            let fault = |s: u64| Some(looks[s as usize]).filter(|l| *l > good).map(|l| l % 4);
            let before = std::cell::Cell::new(0);
            let (judge, _) = judged_by(limits, LAST, &|s, look| {
                // The last one always comes, as the launcher asks for it.
                if fault(s) == Some(0) && s < LAST {
                    return;
                }
                let mut rows = made_rows(&programs, s);
                let mut missed = None;
                match fault(s) {
                    Some(1) if rows.len() > 1 => missed = Some(rows.swap_remove(1).id),
                    Some(2) => rows.last_mut().unwrap().sample = None,
                    Some(3) => rows[0].sample.as_mut().unwrap().stopped = Some(true),
                    _ => {}
                }
                let since = Since {
                    elapsed: Duration::from_secs(s - before.replace(s)),
                    ..ON_TIME
                };
                let gone = |ids: &[ProcessId]| ids.iter().copied().filter(|id| Some(*id) != missed).collect();
                look(Look { since, gone: &gone, ..at(s, &rows, 0, false) });
            });
            let saw_all = |s: &u64| matches!(fault(*s), None | Some(3));
            let seen = (last_life(&programs, LAST)..=LAST).find(saw_all).unwrap_or(LAST);
            if judge.found == Ok(Judged::Alive) {
                proptest::prop_assert!(seen + 60 >= LAST, "nothing since {seen}");
            }
        }
    }

    /// Only the 17 prove something: they were silent for longer than 5 minutes. No recorded silence reaches 15 minutes, because the detector of
    /// that time ended every step after 900 s, and those it ended are left out. That a healthy step stays under the limits is trial T4's to show.
    #[test]
    fn as_many_recorded_steps_are_called_stuck_as_were_silent_for_longer() {
        let steps = RECORDED.split(' ').map(|s| s.split_once(':').unwrap().1);
        assert_eq!(
            steps.map(|n| n.parse::<u64>().unwrap()).sum::<u64>(),
            10_099
        );
        assert_eq!((stuck(30), stuck(15), stuck(5)), (0, 0, 17));
    }
}
