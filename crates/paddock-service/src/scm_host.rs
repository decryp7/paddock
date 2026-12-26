//! The Windows service host (plan X4b): what a [`Kind::SystemService`](crate::Kind) program does when the Service
//! Control Manager starts it with `--service` ([`crate::Verb::WindowsService`]). An app's data, GPU and keys belong to
//! the *user*, while a LocalSystem service lives in session 0 with another profile, so the service is a thin supervisor:
//! it finds the logged-on user's session, starts the program there with that user's token and environment (plus the
//! spec's supervised variable, so the program merges its `PATH` and watches for updates), starts it again when it exits
//! (after a pause, so a crash loop cannot spin) and moves it when the user's session changes. From Pitwall's
//! `service/windows.rs` and Pitcrew's `win_session.rs`.
//!
//! - **Which session.** [`pick_user_session`]: connected before disconnected (a disconnected Remote Desktop session
//!   keeps running its programs), the console before other sessions, then the lowest id; session 0 never. Over Remote
//!   Desktop the console shows the sign-in screen, which is why the console is not simply assumed.
//! - **Not known** ([`Target::NotKnown`]): when the sessions or a session's user can't be asked, a program that runs stays where it
//!   is and none is started; the next look asks again.
//! - **Not LocalSystem** (development: the service runs as a user): `WTSQueryUserToken` is refused, the program starts
//!   as a plain child, which is in that user's session anyway ([`Target::NotSystem`]).
//! - **Stopping** asks the program first (its own `stop` verb, run in the user's session, bounded), waits a grace period
//!   and only then ends it, so work in flight can finish (Pitcrew's graceful stop, without a console trick).
//!
//! The loop is pure over the [`Sessions`] port and a clock, so every path is tested on every OS with a fake; the Win32
//! calls (`WTSEnumerateSessionsW`, `WTSQueryUserToken`, `CreateProcessAsUserW`, the SCM dispatcher) are the native glue
//! (`native::scm`, Windows only). Pitcrew's named-pipe SDDL is the app ↔ service link and belongs to `paddock-ipc` (X13).
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use paddock_env::RepeatedFailure;
use std::time::Duration;

/// A logged-on user's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserSession {
    /// The session id.
    pub id: u32,
    /// Connected (active) rather than disconnected.
    pub active: bool,
}

/// The session the program runs in for the user (see the module documentation). `None` when nobody is logged on.
pub fn pick_user_session(console: Option<u32>, sessions: &[UserSession]) -> Option<u32> {
    sessions
        .iter()
        .filter(|s| s.id != 0)
        .min_by_key(|s| (!s.active, Some(s.id) != console, s.id))
        .map(|s| s.id)
}

/// Adds `NAME=value` to a Windows environment block (UTF-16 `A=1\0B=2\0\0`), keeping the rest; an entry of the same
/// name is replaced.
pub fn env_block_with(block: &[u16], entry: &str) -> Vec<u16> {
    let name: Vec<u16> = entry
        .split('=')
        .next()
        .unwrap_or("")
        .encode_utf16()
        .chain([u16::from(b'=')])
        .collect();
    let mut out = Vec::with_capacity(block.len() + entry.len() + 2);
    let mut i = 0;
    while i < block.len() && block[i] != 0 {
        let end = block[i..]
            .iter()
            .position(|&c| c == 0)
            .map_or(block.len(), |p| i + p);
        let var = &block[i..end];
        let same = var.len() >= name.len()
            && var[..name.len()]
                .iter()
                .zip(&name)
                .all(|(a, b)| lower(*a) == lower(*b));
        if !same {
            out.extend_from_slice(var);
            out.push(0);
        }
        i = end + 1;
    }
    out.extend(entry.encode_utf16());
    out.push(0);
    out.push(0);
    out
}

fn lower(c: u16) -> u16 {
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&c) {
        c + 32
    } else {
        c
    }
}

/// Where the program should run now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Nobody is logged on: run nothing.
    Nobody,
    /// Who is logged on could not be found out, and why: a program that runs is left alone, and none is started.
    NotKnown(String),
    /// The service is not LocalSystem (development): a plain child.
    NotSystem,
    /// This user session.
    Session(u32),
}

/// Who uses a session, as the OS says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionUser {
    /// A user is logged on.
    Someone,
    /// Nobody: it shows the sign-in screen, or it went away since the list was made.
    Nobody,
    /// The service may not ask, because it is not LocalSystem.
    NotSystem,
    /// The question failed, and why.
    NotKnown(String),
}

/// Where the program runs, from the `console` session, the `listed` sessions (or why there is no list) and the answer for each: the first
/// one in the order of [`pick_user_session`] that has a user. An answer that is not known ends the search: a session further down would be a
/// guess, and would move the program to another user.
pub fn target_of(
    console: Option<u32>,
    listed: Result<Vec<UserSession>, String>,
    mut ask: impl FnMut(u32) -> SessionUser,
) -> Target {
    let mut left = match listed {
        Ok(sessions) => sessions,
        Err(why) => return Target::NotKnown(why),
    };
    while let Some(id) = pick_user_session(console, &left) {
        match ask(id) {
            SessionUser::Someone => return Target::Session(id),
            SessionUser::NotSystem => return Target::NotSystem,
            SessionUser::NotKnown(why) => return Target::NotKnown(why),
            SessionUser::Nobody => left.retain(|s| s.id != id),
        }
    }
    // Session 0 has no user, but the answer for it still tells a service that is not LocalSystem.
    if left.iter().any(|s| s.id == 0) && ask(0) == SessionUser::NotSystem {
        return Target::NotSystem;
    }
    Target::Nobody
}

/// Whether a program the host started still runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Life {
    /// It runs.
    Running,
    /// It has ended.
    Ended,
    /// The OS did not say, and why.
    NotKnown(String),
}

/// A program the host started.
pub trait HostedChild: Send {
    /// The session it runs in (`None` for a plain child).
    fn session(&self) -> Option<u32>;
    /// Whether it still runs. What an answer that is not known means is for [`supervise`] to say.
    fn life(&mut self) -> Life;
    /// Asks it to stop (its `stop` verb, bounded); `false` when the request could not be made.
    fn ask_stop(&mut self) -> bool;
    /// Ends it now.
    ///
    /// # Errors
    /// Why it could not be ended; it may still run.
    fn kill(&mut self) -> Result<(), String>;
}

/// The OS as the host sees it: sessions, starting the program, waiting.
pub trait Sessions: Send {
    /// Where the program should run now.
    fn target(&mut self) -> Target;
    /// Starts the program for `target` (never [`Target::Nobody`] or [`Target::NotKnown`]).
    fn start(&mut self, target: &Target) -> Result<Box<dyn HostedChild>, String>;
    /// Waits for the next control event or `timeout`, whichever comes first.
    fn next_event(&mut self, timeout: Duration) -> Option<Control>;
    /// Waits (stopping: the grace period's polls).
    fn pause(&mut self, how_long: Duration);
}

/// What the Service Control Manager tells the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Stop or shut down.
    Stop,
    /// A session was logged on, off, connected or disconnected.
    SessionChange,
}

/// The host's waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostTimings {
    /// How often the child and the sessions are looked at when nothing happens.
    pub poll: Duration,
    /// The pause between an exit (or a failed start) and the next start; also how long a program may go on when the OS does not say
    /// whether it runs.
    pub restart_pause: Duration,
    /// How long a child asked to stop gets before it is ended.
    pub stop_grace: Duration,
}

impl Default for HostTimings {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(500),
            restart_pause: Duration::from_secs(10),
            stop_grace: Duration::from_secs(20),
        }
    }
}

/// What happened, for the service log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// Started for this target.
    Started(Target),
    /// The start failed; tried again after the pause.
    StartFailed(String),
    /// The program exited; started again after the pause.
    Exited,
    /// The OS does not say whether the program runs, and why. It is asked again, and the program is stopped and started again when that
    /// goes on for the pause between two starts.
    LifeNotKnown(String),
    /// The user's session changed; the program is moved.
    Moved,
    /// Stopping: asked the program to stop.
    Stopping,
    /// It did not stop within the grace period and was ended.
    Killed,
    /// It did not stop and could not be ended, and why. No other one is started beside it; it is tried again with a growing pause, and said
    /// again when the reason is another one.
    NotEnded(String),
}

impl HostEvent {
    /// Whether somebody should look at it.
    pub fn level(&self) -> log::Level {
        match self {
            Self::StartFailed(_) | Self::LifeNotKnown(_) | Self::NotEnded(_) => log::Level::Warn,
            Self::Started(_) | Self::Exited | Self::Moved | Self::Stopping | Self::Killed => {
                log::Level::Info
            }
        }
    }
}

/// The longest pause between two tries to end a program.
const END_AGAIN_MOST: Duration = Duration::from_secs(60 * 60);

/// The end of a program that did not work at the first try.
#[derive(Default)]
struct EndAgain {
    left: Duration,
    pause: Duration,
    why: RepeatedFailure,
}

impl EndAgain {
    /// One try, when it is time for one. The first asks the program to stop; the later ones only end it, so nothing is started for them.
    /// The answer says whether the program is over.
    fn try_now(
        &mut self,
        c: &mut dyn HostedChild,
        sys: &mut dyn Sessions,
        t: &HostTimings,
        say: &mut dyn FnMut(HostEvent),
    ) -> bool {
        if !self.left.is_zero() {
            return false;
        }
        let over = if self.pause.is_zero() {
            stop(c, sys, t, &mut self.why, say)
        } else {
            end(c, &mut self.why, say)
        };
        if over {
            *self = Self::default();
        } else {
            self.pause =
                (self.pause * 2).clamp(t.restart_pause, END_AGAIN_MOST.max(t.restart_pause));
            self.left = self.pause;
        }
        over
    }
}

/// Supervises the program until the SCM says stop (see the module documentation). `say` gets each event for the log.
/// Time is the sum of the waits it made, so the restart pause is measured on the port's clock.
pub fn supervise(sys: &mut dyn Sessions, t: &HostTimings, say: &mut dyn FnMut(HostEvent)) {
    let mut child: Option<Box<dyn HostedChild>> = None;
    let mut wait_left = Duration::ZERO;
    let mut life_not_known = Duration::ZERO;
    let mut ending = EndAgain::default();
    loop {
        let event = sys.next_event(t.poll);
        if event == Some(Control::Stop) {
            break;
        }
        wait_left = wait_left.saturating_sub(t.poll);
        ending.left = ending.left.saturating_sub(t.poll);
        let target = sys.target();
        if let Some(c) = child.as_mut() {
            let moved = match (&target, c.session()) {
                (Target::Session(now), Some(was)) => *now != was,
                (Target::Nobody, _) => true,
                (Target::Session(_) | Target::NotSystem | Target::NotKnown(_), _) => false,
            };
            let life = c.life();
            if !matches!(life, Life::NotKnown(_)) {
                life_not_known = Duration::ZERO;
            }
            match life {
                Life::Ended => {
                    say(HostEvent::Exited);
                    child = None;
                    wait_left = t.restart_pause;
                }
                Life::Running | Life::NotKnown(_) if moved => {
                    if ending.pause.is_zero() {
                        say(HostEvent::Moved);
                    }
                    if ending.try_now(c.as_mut(), sys, t, say) {
                        child = None;
                        wait_left = Duration::ZERO;
                    }
                }
                // It is where it belongs again: the next move asks it to stop first, as every first try does.
                Life::Running => ending = EndAgain::default(),
                Life::NotKnown(why) => {
                    if life_not_known.is_zero() {
                        say(HostEvent::LifeNotKnown(why));
                    }
                    life_not_known += t.poll;
                    if life_not_known > t.restart_pause && ending.try_now(c.as_mut(), sys, t, say) {
                        child = None;
                        wait_left = t.restart_pause;
                    }
                }
            }
            if child.is_none() {
                ending = EndAgain::default();
                life_not_known = Duration::ZERO;
            }
        }
        let somewhere = matches!(target, Target::Session(_) | Target::NotSystem);
        if child.is_none() && wait_left.is_zero() && somewhere {
            match sys.start(&target) {
                Ok(c) => {
                    say(HostEvent::Started(target));
                    child = Some(c);
                }
                Err(e) => {
                    say(HostEvent::StartFailed(e));
                    wait_left = t.restart_pause;
                }
            }
        }
    }
    if let Some(mut c) = child {
        stop(c.as_mut(), sys, t, &mut ending.why, say);
    }
}

/// Asks the child to stop, waits up to the grace period, then ends it. Only a child known to have ended is not ended again. The answer says
/// whether it is over: nothing may be started in its place otherwise.
fn stop(
    c: &mut dyn HostedChild,
    sys: &mut dyn Sessions,
    t: &HostTimings,
    why_not: &mut RepeatedFailure,
    say: &mut dyn FnMut(HostEvent),
) -> bool {
    say(HostEvent::Stopping);
    if c.ask_stop() {
        let mut waited = Duration::ZERO;
        while waited < t.stop_grace {
            if c.life() == Life::Ended {
                return true;
            }
            sys.pause(t.poll);
            waited += t.poll;
        }
    }
    end(c, why_not, say)
}

/// Ends the child, unless it is known to be over.
fn end(
    c: &mut dyn HostedChild,
    why_not: &mut RepeatedFailure,
    say: &mut dyn FnMut(HostEvent),
) -> bool {
    if c.life() == Life::Ended {
        return true;
    }
    match c.kill() {
        Ok(()) => {
            say(HostEvent::Killed);
            true
        }
        Err(why) => {
            if why_not.note(&why) {
                say(HostEvent::NotEnded(why));
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_remote_desktop_user_is_found_when_the_console_shows_the_sign_in_screen() {
        let s = |id, active| UserSession { id, active };
        assert_eq!(pick_user_session(Some(1), &[s(2, true)]), Some(2));
        assert_eq!(pick_user_session(None, &[s(2, true)]), Some(2));
        assert_eq!(pick_user_session(Some(1), &[]), None);
        assert_eq!(
            pick_user_session(Some(5), &[s(3, false), s(4, true)]),
            Some(4)
        );
        assert_eq!(
            pick_user_session(Some(5), &[s(4, true), s(5, true)]),
            Some(5)
        );
        assert_eq!(
            pick_user_session(Some(9), &[s(7, true), s(6, true)]),
            Some(6)
        );
        assert_eq!(pick_user_session(None, &[s(8, false)]), Some(8));
        assert_eq!(pick_user_session(Some(0), &[s(0, true)]), None);
    }

    #[test]
    fn an_environment_block_gains_one_entry_and_replaces_its_name() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        let text = |v: Vec<u16>| String::from_utf16_lossy(&v);
        assert_eq!(
            text(env_block_with(&w("A=1\0BB=22\0\0"), "PITWALL_SERVICE=1")),
            "A=1\0BB=22\0PITWALL_SERVICE=1\0\0"
        );
        assert_eq!(
            text(env_block_with(
                &w("pitwall_service=0\0B=2\0\0"),
                "PITWALL_SERVICE=1"
            )),
            "B=2\0PITWALL_SERVICE=1\0\0"
        );
        assert_eq!(text(env_block_with(&[0, 0], "X=1")), "X=1\0\0");
        assert_eq!(text(env_block_with(&[], "X=1")), "X=1\0\0");
        assert_eq!(
            text(env_block_with(&w("XY=1\0\0"), "X=1")),
            "XY=1\0X=1\0\0",
            "a longer name is another variable"
        );
        assert_eq!(
            text(env_block_with(&w("A=1"), "X=1")),
            "A=1\0X=1\0\0",
            "an unterminated block"
        );
    }

    /// One scripted world: the targets in turn (the last repeats), events in turn, start results, the children's exits.
    #[derive(Default)]
    struct World {
        targets: VecDeque<Target>,
        events: VecDeque<Option<Control>>,
        start_fails: u32,
        log: Arc<Mutex<Vec<String>>>,
        /// Polls after which each new child exits on its own (`None`: never).
        child_lives: Option<u32>,
        /// Answers of the first child about its life that are not known: from which poll on, and how many.
        silent: Option<(u32, u32)>,
        /// Whether children obey `stop`.
        obey_stop: bool,
        /// Whether the stop verb can be run.
        can_ask: bool,
        /// How many times a child can't be ended.
        kill_fails: u32,
        clock: Duration,
        /// The same time, for the children.
        ms: Arc<AtomicU64>,
    }

    struct Kid {
        session: Option<u32>,
        log: Arc<Mutex<Vec<String>>>,
        lives: Option<u32>,
        silent: Option<(u32, u32)>,
        asked: bool,
        obey: bool,
        can_ask: bool,
        kill_fails: u32,
        ms: Arc<AtomicU64>,
        dead: bool,
    }

    impl HostedChild for Kid {
        fn session(&self) -> Option<u32> {
            self.session
        }
        fn life(&mut self) -> Life {
            match self.silent.as_mut() {
                Some((0, 0)) | None => {}
                Some((0, n)) => {
                    *n -= 1;
                    return Life::NotKnown("the handle is bad".into());
                }
                Some((after, _)) => *after -= 1,
            }
            if let Some(n) = self.lives.as_mut() {
                if *n == 0 {
                    self.dead = true;
                } else {
                    *n -= 1;
                }
            }
            if self.dead || (self.asked && self.obey) {
                Life::Ended
            } else {
                Life::Running
            }
        }
        fn ask_stop(&mut self) -> bool {
            self.log.lock().unwrap().push("ask stop".into());
            self.asked = self.can_ask;
            self.can_ask
        }
        fn kill(&mut self) -> Result<(), String> {
            if self.kill_fails > 0 {
                self.kill_fails -= 1;
                let at = self.ms.load(Ordering::Relaxed);
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("kill failed at {at}"));
                return Err("access is denied".into());
            }
            self.log.lock().unwrap().push("kill".into());
            self.dead = true;
            Ok(())
        }
    }

    impl Sessions for World {
        fn target(&mut self) -> Target {
            if self.targets.len() > 1 {
                self.targets.pop_front().unwrap_or(Target::Nobody)
            } else {
                self.targets.front().cloned().unwrap_or(Target::Nobody)
            }
        }
        fn start(&mut self, target: &Target) -> Result<Box<dyn HostedChild>, String> {
            if self.start_fails > 0 {
                self.start_fails -= 1;
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("start failed {target:?}"));
                return Err("no token".into());
            }
            self.log
                .lock()
                .unwrap()
                .push(format!("start {target:?} at {}", self.clock.as_millis()));
            Ok(Box::new(Kid {
                session: match target {
                    Target::Session(s) => Some(*s),
                    _ => None,
                },
                log: self.log.clone(),
                lives: self.child_lives,
                silent: self.silent.take(),
                asked: false,
                obey: self.obey_stop,
                can_ask: self.can_ask,
                kill_fails: std::mem::take(&mut self.kill_fails),
                ms: self.ms.clone(),
                dead: false,
            }))
        }
        fn next_event(&mut self, timeout: Duration) -> Option<Control> {
            self.clock += timeout;
            self.ms
                .store(self.clock.as_millis() as u64, Ordering::Relaxed);
            self.events.pop_front().unwrap_or(Some(Control::Stop))
        }
        fn pause(&mut self, how_long: Duration) {
            self.clock += how_long;
            self.ms
                .store(self.clock.as_millis() as u64, Ordering::Relaxed);
        }
    }

    fn run(w: &mut World) -> (Vec<String>, Vec<HostEvent>) {
        let mut said = Vec::new();
        supervise(w, &HostTimings::default(), &mut |e| said.push(e));
        let log = w.log.lock().unwrap().clone();
        (log, said)
    }

    fn polls(n: usize) -> VecDeque<Option<Control>> {
        std::iter::repeat_n(None, n).collect()
    }

    #[test]
    fn the_program_starts_in_the_users_session_and_stops_gracefully_with_the_service() {
        let mut w = World {
            targets: [Target::Session(2)].into(),
            events: polls(3),
            obey_stop: true,
            can_ask: true,
            ..World::default()
        };
        let (log, said) = run(&mut w);
        assert_eq!(log, ["start Session(2) at 500", "ask stop"]);
        assert_eq!(
            said,
            [HostEvent::Started(Target::Session(2)), HostEvent::Stopping]
        );
    }

    #[test]
    fn a_program_that_ignores_stop_is_ended_after_the_grace_period() {
        let mut w = World {
            targets: [Target::Session(2)].into(),
            events: polls(1),
            can_ask: true,
            ..World::default()
        };
        let (log, said) = run(&mut w);
        assert_eq!(log, ["start Session(2) at 500", "ask stop", "kill"]);
        assert!(said.contains(&HostEvent::Killed));
        assert!(
            w.clock >= HostTimings::default().stop_grace,
            "the grace period was given"
        );
        // The stop verb cannot even be run: ended at once.
        let mut w = World {
            targets: [Target::Session(2)].into(),
            events: polls(1),
            ..World::default()
        };
        let before = Duration::from_millis(1000);
        let (log, _) = run(&mut w);
        assert_eq!(log, ["start Session(2) at 500", "ask stop", "kill"]);
        assert_eq!(w.clock, before, "no grace wait without a stop request");
    }

    #[test]
    fn an_exit_is_restarted_after_the_pause_so_a_crash_loop_cannot_spin() {
        let t = HostTimings::default();
        let n = (t.restart_pause.as_millis() / t.poll.as_millis()) as usize;
        let mut w = World {
            targets: [Target::Session(3)].into(),
            events: polls(n + 4),
            child_lives: Some(0),
            obey_stop: true,
            can_ask: true,
            ..World::default()
        };
        let (log, said) = run(&mut w);
        let starts: Vec<&String> = log.iter().filter(|l| l.starts_with("start ")).collect();
        assert_eq!(starts.len(), 2, "{log:?}");
        let at = |s: &str| s.rsplit(' ').next().unwrap().parse::<u64>().unwrap();
        assert!(at(starts[1]) - at(starts[0]) >= t.restart_pause.as_millis() as u64);
        assert!(said.contains(&HostEvent::Exited));
    }

    #[test]
    fn a_session_change_moves_the_program_and_nobody_logged_on_runs_nothing() {
        let mut w = World {
            targets: [Target::Session(1), Target::Session(1), Target::Session(4)].into(),
            events: [None, Some(Control::SessionChange), None].into(),
            obey_stop: true,
            can_ask: true,
            ..World::default()
        };
        let (log, said) = run(&mut w);
        assert_eq!(
            log,
            [
                "start Session(1) at 500",
                "ask stop",
                "start Session(4) at 1500",
                "ask stop"
            ]
        );
        assert!(said.contains(&HostEvent::Moved));
        let mut w = World {
            targets: [Target::Session(1), Target::Nobody].into(),
            events: polls(4),
            obey_stop: true,
            can_ask: true,
            ..World::default()
        };
        let (log, _) = run(&mut w);
        assert_eq!(
            log,
            ["start Session(1) at 500", "ask stop"],
            "logged off: stopped, nothing started"
        );
    }

    /// Security review, P2: a failed look at the sessions was read as "nobody is signed in", so the running program was stopped, or moved
    /// to a second user.
    #[test]
    fn who_is_signed_in_not_known_stops_nothing_and_starts_nothing() {
        let not_known = || Target::NotKnown("the list failed".into());
        let run_for = |targets: Vec<Target>| {
            let mut w = World {
                events: polls(targets.len()),
                targets: targets.into(),
                obey_stop: true,
                can_ask: true,
                ..World::default()
            };
            run(&mut w)
        };
        let (log, said) = run_for(vec![Target::Session(2), not_known(), Target::Session(2)]);
        // The last "ask stop" is the end of the service itself.
        assert_eq!(log, ["start Session(2) at 500", "ask stop"]);
        assert!(!said.contains(&HostEvent::Moved), "{said:?}");
        let (log, _) = run_for(vec![Target::NotSystem, not_known(), Target::NotSystem]);
        assert_eq!(log, ["start NotSystem at 500", "ask stop"]);
        let (log, said) = run_for(vec![not_known(), not_known()]);
        assert!(log.is_empty() && said.is_empty(), "{log:?} {said:?}");
        // As soon as it is known, it starts there.
        let (log, _) = run_for(vec![not_known(), Target::Session(3)]);
        assert_eq!(log, ["start Session(3) at 1000", "ask stop"]);
    }

    #[test]
    fn the_first_session_that_is_not_known_ends_the_search() {
        use SessionUser::{Nobody, NotKnown, NotSystem, Someone};
        let s = |id, active| UserSession { id, active };
        let bad = || NotKnown("refused".into());
        let both = || Ok(vec![s(2, true), s(5, true)]);
        let not_known = |why: &str| Target::NotKnown(why.into());
        // Console, sessions, the answers for session 2, for session 5 and for any other.
        for (listed, answers, want) in [
            (
                Err("no list".into()),
                [Someone, Someone, Someone],
                not_known("no list"),
            ),
            (both(), [Someone, Someone, bad()], Target::Session(5)),
            (both(), [Someone, bad(), bad()], not_known("refused")),
            (both(), [bad(), Someone, bad()], Target::Session(5)),
            (both(), [bad(), Nobody, bad()], not_known("refused")),
            (both(), [Someone, Nobody, bad()], Target::Session(2)),
            (both(), [Nobody, Nobody, bad()], Target::Nobody),
            (both(), [NotSystem, NotSystem, NotSystem], Target::NotSystem),
            (Ok(vec![]), [Someone, Someone, Someone], Target::Nobody),
            // Session 0 never has the user, but its answer says that the service is not LocalSystem.
            (
                Ok(vec![s(0, false)]),
                [bad(), bad(), Someone],
                Target::Nobody,
            ),
            (
                Ok(vec![s(0, false)]),
                [bad(), bad(), NotSystem],
                Target::NotSystem,
            ),
            (Ok(vec![s(0, false)]), [bad(), bad(), bad()], Target::Nobody),
        ] {
            let text = format!("{listed:?} {answers:?}");
            let [two, five, other] = answers;
            let got = target_of(Some(5), listed, |id| match id {
                2 => two.clone(),
                5 => five.clone(),
                _ => other.clone(),
            });
            assert_eq!(got, want, "{text}");
        }
    }

    /// Security review, P3: a wait that failed was read as "still runs", so the program was never started again.
    #[test]
    fn a_program_nobody_can_ask_about_is_asked_again_and_then_replaced() {
        let t = HostTimings::default();
        let pause = (t.restart_pause.as_millis() / t.poll.as_millis()) as usize;
        let world = |silent, events| World {
            targets: [Target::Session(2)].into(),
            events: polls(events),
            silent: Some(silent),
            obey_stop: true,
            can_ask: true,
            ..World::default()
        };
        // It goes by: nothing is stopped.
        let mut w = world((1, 3), 8);
        let (log, said) = run(&mut w);
        assert_eq!(log, ["start Session(2) at 500", "ask stop"]);
        let told = HostEvent::LifeNotKnown("the handle is bad".into());
        assert_eq!(said.iter().filter(|e| **e == told).count(), 1, "said once");
        // It stays: the program is stopped the usual way, and a new one is started after the pause.
        let mut w = world((1, u32::MAX), 3 * pause);
        let (log, said) = run(&mut w);
        assert_eq!(log[..3], ["start Session(2) at 500", "ask stop", "kill"]);
        assert!(log[3].starts_with("start Session(2)"), "{log:?}");
        assert_eq!(said.iter().filter(|e| **e == told).count(), 1);
        // A program that is moved meanwhile does not wait for the answer.
        let mut w = world((1, 2), 4);
        w.targets = [Target::Session(2), Target::Session(2), Target::Session(4)].into();
        let (log, _) = run(&mut w);
        assert_eq!(log[1], "ask stop");
        assert!(log[2].starts_with("start Session(4)"), "{log:?}");
    }

    /// Security review, P3: an end that failed was only logged, and a second program was started beside the first. Then it was tried every
    /// 10 seconds for ever, each time with a stop helper and three lines in the log.
    #[test]
    fn a_program_that_cannot_be_ended_gets_no_second_one_beside_it_and_few_words() {
        let world = |targets: Vec<Target>, silent, kill_fails, events| World {
            targets: targets.into(),
            events: polls(events),
            silent,
            kill_fails,
            ..World::default()
        };
        let moved = || vec![Target::Session(2), Target::Session(4)];
        let failed = HostEvent::NotEnded("access is denied".into());
        assert_eq!(failed.level(), log::Level::Warn);
        for mut w in [
            world(moved(), None, 3, 300),
            world(vec![Target::Session(2)], Some((1, u32::MAX)), 3, 300),
        ] {
            let (log, said) = run(&mut w);
            let what: Vec<&str> = log.iter().map(|l| &l[..l.len().min(11)]).collect();
            assert_eq!(
                what[..7],
                [
                    "start Sessi",
                    "ask stop",
                    "kill failed",
                    "kill failed",
                    "kill failed",
                    "kill",
                    "start Sessi"
                ],
                "{log:?}"
            );
            let at: Vec<u64> = log[2..5]
                .iter()
                .map(|l| l.rsplit(' ').next().unwrap().parse().unwrap())
                .collect();
            assert_eq!([at[1] - at[0], at[2] - at[1]], [10_000, 20_000], "{log:?}");
            assert_eq!(said.iter().filter(|e| **e == failed).count(), 1, "{said:?}");
        }
        // One day, with half a second between two looks.
        let mut w = world(moved(), None, u32::MAX, 2 * 24 * 60 * 60);
        let (log, said) = run(&mut w);
        assert!((24..40).contains(&log.len()), "{}", log.len());
        assert_eq!(
            log.iter().filter(|l| *l == "ask stop").count(),
            2,
            "the move, and the end of the service"
        );
        assert!(said.len() < 8, "{said:?}");
    }

    /// A program that is to stay again, and one that took another's place, is asked to stop before it is ended.
    #[test]
    fn after_an_end_that_failed_the_next_program_to_go_is_asked_first() {
        let s = Target::Session;
        for (targets, child_lives, want) in [
            // Switched there, back, and there again.
            (
                [s(2), s(4), s(2), s(4)],
                None,
                [
                    "start",
                    "ask",
                    "kill failed",
                    "ask",
                    "kill",
                    "start",
                    "ask",
                    "kill",
                ],
            ),
            // The first ended by itself in the meantime; the second one has to go at once.
            (
                [s(2), s(4), s(4), s(4)],
                Some(3),
                [
                    "start",
                    "ask",
                    "kill failed",
                    "start",
                    "ask",
                    "kill",
                    "start",
                    "start",
                ],
            ),
        ] {
            let mut w = World {
                targets: targets.into(),
                events: polls(60),
                kill_fails: 1,
                child_lives,
                ..World::default()
            };
            if child_lives.is_some() {
                // The second one starts at 12 s, after the pause, and the user changes before anybody has looked at it.
                w.targets.extend(std::iter::repeat_n(s(4), 20));
                w.targets.push_back(s(6));
            }
            let (log, _) = run(&mut w);
            let what: Vec<&str> = log
                .iter()
                .map(|l| {
                    ["start", "ask", "kill failed", "kill"]
                        .into_iter()
                        .find(|w| l.starts_with(w))
                        .unwrap()
                })
                .collect();
            assert_eq!(what[..want.len().min(what.len())], want, "{log:?}");
        }
    }

    #[test]
    fn a_failed_start_is_retried_after_the_pause_and_a_development_service_starts_a_plain_child() {
        let t = HostTimings::default();
        let n = (t.restart_pause.as_millis() / t.poll.as_millis()) as usize;
        let mut w = World {
            targets: [Target::NotSystem].into(),
            events: polls(n + 2),
            start_fails: 1,
            obey_stop: true,
            can_ask: true,
            ..World::default()
        };
        let (log, said) = run(&mut w);
        assert_eq!(
            log.first().map(String::as_str),
            Some("start failed NotSystem")
        );
        assert!(
            log.iter().any(|l| l.starts_with("start NotSystem")),
            "{log:?}"
        );
        assert!(matches!(&said[0], HostEvent::StartFailed(e) if e == "no token"));
        // Stop arrives before anything ran: nothing to stop.
        let mut w = World::default();
        assert_eq!(run(&mut w), (vec![], vec![]));
        assert_eq!(HostTimings::default().poll, Duration::from_millis(500));
    }
}
