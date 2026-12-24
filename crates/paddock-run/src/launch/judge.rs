//! What the looks at a step say of it: at work, silent, spinning, waiting for a lock, or not known. Pure: the looks come in, a finding and
//! the counts for the record go out. It ends nothing itself: the launcher does, and only where [`Limits::ends`] says so.

use crate::programs::{Judge, Judged, Unread};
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
    /// Never [`Judged::Alive`].
    pub what: Judged,
    /// The silence, or for a spin the processor time.
    pub after: Duration,
}

impl Finding {
    /// Whether it can end a step, on macOS or elsewhere. A wait for a lock is no fault of the one that waits, and ending it helps nobody. On
    /// macOS a spin is only reported (ADR 0131).
    pub(super) fn can_end(&self, macos: bool) -> bool {
        match self.what {
            Judged::Silence => true,
            Judged::Spin => !macos,
            Judged::Waiting | Judged::Alive => false,
        }
    }

    /// What the output of the step says of it; `ends`: it ends the step.
    pub fn text(&self, ends: bool) -> String {
        let s = self.after.as_secs_f64();
        let what = match self.what {
            Judged::Waiting => format!("silent for {s:.0} s, waiting for a lock of cargo"),
            Judged::Spin => {
                format!("stuck? {s:.0} s of processor time and nothing printed, read or written")
            }
            Judged::Silence | Judged::Alive => format!(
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

/// The judge of one step.
#[derive(Debug, Clone)]
pub(super) struct Judging {
    due: u64,
    looks: u64,
    not_measured: u64,
    found: Judged,
}

impl Judging {
    pub fn new() -> Judging {
        Judging {
            due: 0,
            looks: 0,
            not_measured: 0,
            found: Judged::Alive,
        }
    }

    /// The detector whose verdicts this judge takes.
    pub fn watch(limits: Limits) -> HangWatch {
        HangWatch::new(limits.silence, 0).spinning_processor(limits.spin)
    }

    /// Takes the verdict of one look; `due` were planned since the one before, `waits` is the proof that the step waits for a lock.
    /// A finding comes back once, when it is new. What was found stays, also when the step goes on: ending it would have been wrong then.
    pub fn take(&mut self, verdict: Verdict, due: u64, waits: bool) -> Option<Finding> {
        self.due = self.due.saturating_add(due);
        self.looks += 1;
        let (what, after) = match verdict {
            Verdict::NotMeasured => {
                self.not_measured += 1;
                return None;
            }
            Verdict::Alive => return None,
            Verdict::Hung(quiet) if waits => (Judged::Waiting, quiet),
            Verdict::Hung(quiet) => (Judged::Silence, quiet),
            Verdict::Spinning(spun) => (Judged::Spin, spun),
        };
        // A wait is no fault of the step, and a spin may only be reported; what comes after them can be more.
        let weight = |found| match found {
            Judged::Alive => 0,
            Judged::Waiting => 1,
            Judged::Spin => 2,
            Judged::Silence => 3,
        };
        if weight(what) <= weight(self.found) || !self.is_measured() {
            return None;
        }
        self.found = what;
        Some(Finding { what, after })
    }

    /// Whether more than half of the looks that were due could see the step. With fewer, neither "at work" nor "stuck" is known.
    fn is_measured(&self) -> bool {
        let seen = self.looks - self.not_measured;
        seen.saturating_mul(2) > self.due.max(self.looks)
    }

    /// For the record.
    pub fn end(&self) -> Judge {
        Judge {
            found: if self.looks == 0 {
                // It had ended before the first look.
                Err(Unread::Gone)
            } else if self.found != Judged::Alive || self.is_measured() {
                // A finding was made while enough looks could see; it stays.
                Ok(self.found)
            } else {
                Err(Unread::Failed)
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
        first: Option<Judged>,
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

    const LIMITS: Limits = Limits {
        silence: Duration::from_secs(1800),
        spin: Duration::from_secs(900),
        ends: false,
    };

    /// Hands on the looks of one second.
    type Second<'a> = dyn Fn(u64, &mut dyn FnMut(Look<'_>)) + 'a;

    /// What the judge says of the looks `each` gives for the seconds up to `secs`, and the findings it said.
    fn judged(secs: u64, each: &Second<'_>) -> (Judge, Vec<Finding>) {
        let name = |_: ProcessId| Some("cc".to_string());
        let listed = |_: &str| true;
        let root = row(1, None, None, 0).id;
        let step = Span::step(root, 1);
        let mut tree = Tree::new(root, step, Program::of("cc", listed), &listed, &name)
            .judged_by(Some(LIMITS));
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
        (end.judge, said)
    }

    /// One look of second `s` over `rows`.
    fn at<'a>(s: u64, rows: &'a [TreeRow], output: u64, waits: bool) -> Look<'a> {
        Look {
            at: s * SECOND,
            passed_ms: 1000,
            due: 1,
            rows,
            output,
            waits,
            held: false,
            paused: &|| false,
            gone: &<[ProcessId]>::to_vec,
        }
    }

    #[test]
    fn a_wait_for_a_lock_never_ends_a_step_and_a_spin_does_not_on_macos() {
        for (what, elsewhere, macos) in [
            (Judged::Silence, true, true),
            (Judged::Spin, true, false),
            (Judged::Waiting, false, false),
            (Judged::Alive, false, false),
        ] {
            let found = Finding {
                what,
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
                first: Some(Judged::Spin),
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
                found: Err(Unread::Failed),
                ..IDLE
            },
            Case {
                what: "a few looks could not read: they make the silence longer, not known",
                cpu: |s| (s % 10 != 0).then_some(1.0),
                secs: 1900,
                ..IDLE
            },
            Case {
                what: "a few looks could not read, and the others show the whole limit",
                cpu: |s| (s % 10 != 0).then_some(1.0),
                secs: 2100,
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
            let stuck = c.found.ok().filter(|f| *f != Judged::Alive);
            let want: Vec<Judged> = c.first.into_iter().chain(stuck).collect();
            let said: Vec<Judged> = said.iter().map(|f| f.what).collect();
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

    /// Nothing of this is the step's fault: it is paused, or its output cannot go on because of us.
    #[test]
    fn a_paused_step_and_one_whose_output_we_hold_are_not_stuck() {
        let mut paused = row(1, None, Some(1.0), 7);
        if let Some(sample) = &mut paused.sample {
            sample.stopped = Some(true);
        }
        let still = row(1, None, Some(1.0), 7);
        let found = |rows: &[TreeRow], held: bool, asked: bool| {
            let (judge, _) = judged(4000, &|s, look| {
                look(Look {
                    held,
                    paused: &|| asked,
                    ..at(s, rows, 0, false)
                })
            });
            judge.found
        };
        assert_eq!(found(&[still], false, false), Ok(Judged::Silence));
        assert_eq!(found(&[still], true, false), Ok(Judged::Alive), "held");
        assert_eq!(found(&[paused], false, false), Ok(Judged::Alive), "paused");
        assert_eq!(
            found(&[still], false, true),
            Ok(Judged::Alive),
            "paused, on Windows"
        );
        // It is paused for 29 minutes and then has its whole limit again.
        let (judge, _) = judged(3000, &|s, look| {
            look(at(s, &[if s < 1740 { paused } else { still }], 0, false))
        });
        assert_eq!(judge.found, Ok(Judged::Alive));
    }

    /// The looks that did not come count too: a launcher that got a turn once in a minute has not seen the step.
    #[test]
    fn looks_that_did_not_come_are_not_measured_either() {
        let rows = [row(1, None, Some(1.0), 7)];
        let with = |due: u64, passed_ms: u64| {
            judged(1900, &|s, look| {
                look(Look {
                    due,
                    passed_ms,
                    ..at(s, &rows, 0, false)
                })
            })
        };
        let (judge, said) = with(60, 2000);
        assert_eq!((judge.found, said.len()), (Err(Unread::Failed), 0));
        assert_eq!((judge.due, judge.looks), (60 * 1901, 1901));
        assert_eq!(with(1, 2000).0.found, Ok(Judged::Silence));
    }

    /// The look at a step that has ended says nothing of it.
    #[test]
    fn the_look_after_the_end_is_not_judged() {
        let blind = [row(1, None, None, 0)];
        let last = |s: u64| Look {
            due: 0,
            ..at(s, &blind, 0, false)
        };
        let (judge, _) = judged(0, &|s, look| look(last(s)));
        assert_eq!((judge.found, judge.looks), (Err(Unread::Gone), 0));
        let (judge, _) = judged(1, &|s, look| {
            if s == 0 {
                look(at(s, &[row(1, None, Some(0.1), 1)], 0, false));
            } else {
                look(last(s));
            }
        });
        assert_eq!((judge.found, judge.looks), (Ok(Judged::Alive), 1));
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
        let second = Duration::from_secs(1);
        let read = Some(paddock_proc::Progress::default());
        let of = |silence: u64| {
            let (mut watch, mut judge) = (Judging::watch(limits), Judging::new());
            watch.look(second, 1, read);
            for _ in 0..silence {
                judge.take(watch.look(second, 1, read), 1, false);
            }
            judge.take(watch.look(second, 2, read), 1, false);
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

    #[test]
    fn no_recorded_step_is_called_stuck_at_the_limits_and_seventeen_are_at_five_minutes() {
        let steps = RECORDED.split(' ').map(|s| s.split_once(':').unwrap().1);
        assert_eq!(
            steps.map(|n| n.parse::<u64>().unwrap()).sum::<u64>(),
            10_099
        );
        assert_eq!((stuck(30), stuck(15), stuck(5)), (0, 0, 17));
    }
}
