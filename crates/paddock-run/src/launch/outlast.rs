//! What a step's end does about its programs that had not ended at once: it asks each once more, waits for them and says what became of them.
//!
//! On Windows the end of a test does not end all that it started. nextest gives each test a job that programs may leave, and a shell of Git for
//! Windows starts its programs outside of it (measured in run 13096: `sleep` was in the launcher's job and not in the inner one, and outlived
//! that one's end; in a job that nobody may leave it did not). So the launcher meets them. Why one, `du.exe` in run 12987, was still there
//! 0.9 s after the launcher's own order is not known.

use paddock_proc::gone::{self, ThisMachine};
use paddock_proc::{Ending, Leftover, Presence, ProcessId};
use std::cell::{Cell, RefCell};
use std::time::Duration;

/// What it asks of the machine. A test has one without a real program.
pub(super) trait Machine: gone::Machine {
    /// Tells one program to end, if its number is still its own.
    fn end(&self, id: ProcessId) -> Ending;
}

/// This machine, for a person who can end the wait with a stop.
pub(super) struct ThisStep<'a> {
    clock: ThisMachine,
    stop: RefCell<super::Stop<'a>>,
    stopped: Cell<bool>,
}

impl<'a> ThisStep<'a> {
    /// The time starts now.
    pub(super) fn now(stop: super::Stop<'a>) -> ThisStep<'a> {
        ThisStep {
            clock: ThisMachine::now(),
            stop: RefCell::new(stop),
            stopped: Cell::new(false),
        }
    }
}

impl gone::Machine for ThisStep<'_> {
    fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
        self.clock.look(ids)
    }

    fn now(&self) -> Duration {
        self.clock.now()
    }

    fn pause(&self, pause: Duration) {
        self.clock.pause(pause);
    }

    fn give_up(&self) -> bool {
        #[cfg(test)]
        if super::KEPT.get() {
            return true;
        }
        let mut stop = self.stop.borrow_mut();
        let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (*stop)()));
        // Where the asking itself fails, nobody could end the wait any more, so it ends now.
        if !matches!(asked, Ok(None)) {
            self.stopped.set(true);
        }
        self.stopped.get()
    }
}

impl Machine for ThisStep<'_> {
    fn end(&self, id: ProcessId) -> Ending {
        #[cfg(test)]
        if super::KEPT.get() {
            return Ending::Refused;
        }
        paddock_proc::end(id)
    }
}

/// The newer answer about who is left. Only those that `leftover` names are waited for: of the others there is nobody to ask.
pub(super) fn waited_for(
    on: &dyn Machine,
    leftover: Leftover,
    tell: &mut dyn FnMut(&str),
) -> Leftover {
    let Leftover::Programs(ids, others) = leftover else {
        return leftover;
    };
    // Before anything else: nobody can name a program that has ended.
    let names: Vec<String> = ids.iter().map(|id| super::named(*id)).collect();
    // per-item: the few programs of one step that its end did not end
    let asked: Vec<String> = ids
        .iter()
        .zip(&names)
        .map(|(id, name)| format!("{name}: {}", answer(on.end(*id))))
        .collect();
    tell(&format!(
        "{} of the step's programs had not ended yet, so each was told to end once more ({}). Now their end is waited for; a stop ends this wait",
        ids.len(),
        asked.join("; ")
    ));
    let began = on.now();
    let left = gone::wait_gone_on(on, &ids, tell);
    let took = on.now().saturating_sub(began).as_secs_f64();
    let (mut ended, mut run, mut dark) = (Vec::new(), Vec::new(), Vec::new());
    let (mut still, mut unseen) = (Vec::new(), Vec::new());
    for (id, name) in ids.iter().zip(names) {
        match left.iter().find(|(of, _)| of == id).map(|(_, seen)| seen) {
            None | Some(Presence::Gone) => ended.push(name),
            Some(Presence::Running) => {
                run.push(name);
                still.push(*id);
            }
            Some(Presence::Unknown) => {
                dark.push(name);
                unseen.push(*id);
            }
        }
    }
    let parts: Vec<String> = [
        ("ended", ended),
        ("still there", run),
        ("cannot be looked at", dark),
    ]
    .into_iter()
    .filter(|(_, names)| !names.is_empty())
    .map(|(what, names)| format!("{what}: {}", names.join(", ")))
    .collect();
    tell(&format!("after {took:.1} s {}", parts.join("; ")));
    let named = match (still.is_empty(), others) {
        (false, others) => Leftover::Programs(still, others),
        (true, Some(why)) => Leftover::NotKnown(why),
        (true, None) => Leftover::Nobody,
    };
    named.and(super::unseen(&unseen))
}

/// What the system answered to the second order.
fn answer(ending: Ending) -> &'static str {
    match ending {
        Ending::Ended => "the system took the order",
        Ending::Refused => "the system refused",
        Ending::Gone => "it had ended by then",
        Ending::NotOurs(_) => "it had ended by then, and its number is another program's",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_proc::StartTime;

    /// Programs 1, 2, ...: what the order is answered, when the program ends (`None`: never), and what a look says until then.
    struct Script {
        clock: Cell<Duration>,
        programs: Vec<(Ending, Option<Duration>, Presence)>,
        told: RefCell<Vec<ProcessId>>,
        patience: Duration,
    }

    fn id(n: u32) -> ProcessId {
        ProcessId::new(4_000_000 + n, StartTime::from_micros(1))
    }

    impl gone::Machine for Script {
        fn look(&self, ids: &[ProcessId]) -> Vec<Presence> {
            let of = |id: &ProcessId| self.programs[(id.pid() - 4_000_001) as usize];
            ids.iter()
                .map(|id| match of(id) {
                    (_, Some(at), _) if self.clock.get() >= at => Presence::Gone,
                    (_, _, until) => until,
                })
                .collect()
        }
        fn now(&self) -> Duration {
            self.clock.get()
        }
        fn pause(&self, pause: Duration) {
            self.clock.set(self.clock.get() + pause);
        }
        fn give_up(&self) -> bool {
            self.clock.get() >= self.patience
        }
    }

    impl Machine for Script {
        fn end(&self, id: ProcessId) -> Ending {
            self.told.borrow_mut().push(id);
            self.programs[(id.pid() - 4_000_001) as usize].0
        }
    }

    fn wait(
        programs: &[(Ending, Option<Duration>, Presence)],
        patience: Duration,
        others: Option<&str>,
    ) -> (Leftover, Vec<String>, usize) {
        let on = Script {
            clock: Cell::default(),
            programs: programs.to_vec(),
            told: RefCell::default(),
            patience,
        };
        let ids = (1..).take(programs.len()).map(id).collect();
        let mut said = Vec::new();
        let left = Leftover::Programs(ids, others.map(String::from));
        let left = waited_for(&on, left, &mut |line| said.push(line.to_string()));
        (left, said, on.told.into_inner().len())
    }

    #[test]
    fn each_is_asked_waited_for_and_named_with_what_became_of_it() {
        use Presence::{Running, Unknown};
        let s = Duration::from_secs;
        let long = s(3600);

        // A slow end, as du.exe on Windows (run 12987): it ended, and nobody is left.
        let (left, said, asked) = wait(&[(Ending::Ended, Some(s(4)), Running)], long, None);
        assert_eq!((left, asked), (Leftover::Nobody, 1));
        assert!(
            said[0].contains("(4000001): the system took the order"),
            "{said:?}"
        );
        assert!(
            said[1].starts_with("after 4.") && said[1].contains(" s ended: "),
            "{said:?}"
        );
        assert!(!said[1].contains("still there"), "{said:?}");

        // The three answers of the last look stay apart, and what was not known before stays so.
        let mixed = [
            (Ending::Gone, Some(s(0)), Running),
            (Ending::Refused, None, Running),
            (Ending::Refused, None, Unknown),
        ];
        let (left, said, asked) = wait(&mixed, long, Some("no answer"));
        let Leftover::Programs(ids, Some(why)) = &left else {
            panic!("{left:?}")
        };
        assert_eq!((ids.as_slice(), asked), (&[id(2)][..], 3));
        assert!(
            why.contains("no answer") && why.contains("4000003"),
            "{why}"
        );
        assert!(
            said[0].contains("(4000002): the system refused"),
            "{said:?}"
        );
        let last = said.last().unwrap();
        for part in [
            "ended: ? (4000001)",
            "still there: ? (4000002)",
            "cannot be looked at: ? (4000003)",
        ] {
            assert!(last.contains(part), "{last}");
        }

        // One that nobody can look at has not ended.
        let (left, _, _) = wait(&mixed[2..], long, None);
        assert!(matches!(left, Leftover::NotKnown(_)), "{left:?}");
    }

    #[test]
    fn a_stop_ends_the_wait_and_what_runs_is_still_named() {
        let never = (Ending::Ended, None, Presence::Running);
        let (left, said, _) = wait(&[never], Duration::from_secs(3), None);
        assert_eq!(left, Leftover::Programs(vec![id(1)], None));
        assert!(said.last().unwrap().starts_with("after 3."), "{said:?}");
    }

    /// The person's stop is asked at each look, and one that came stays.
    #[test]
    fn a_stop_that_came_once_ends_the_wait() {
        use gone::Machine as _;
        let mut stops = [None, Some(15), None].into_iter();
        let mut stop = || stops.next().flatten();
        let on = ThisStep::now(&mut stop);
        let looks = [on.give_up(), on.give_up(), on.give_up()];
        assert_eq!(looks, [false, true, true]);
        let mut broken = || panic!("the stop itself fails");
        assert!(ThisStep::now(&mut broken).give_up());
    }

    #[test]
    fn nobody_is_asked_when_nobody_is_named() {
        let on = Script {
            clock: Cell::default(),
            programs: Vec::new(),
            told: RefCell::default(),
            patience: Duration::ZERO,
        };
        for left in [Leftover::Nobody, Leftover::NotKnown("no answer".into())] {
            assert_eq!(
                waited_for(&on, left.clone(), &mut |line| panic!("{line}")),
                left
            );
        }
    }
}
