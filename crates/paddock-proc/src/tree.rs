//! Ending processes: a whole tree (`kill_tree`), one process politely (`ask`) or at once (`end`), and both with a
//! grace period (`terminate`). Also liveness and leak checks.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::Leftover;
use crate::identity::{Ending, Holder, ProcessId, StartTime, holder, warn_not_ours};
use crate::sys::Exists;
use crate::usage::{self, Table};
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate};

/// How a process ended under [`terminate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terminated {
    /// It was not running.
    Gone,
    /// It stopped within the grace period after the polite request.
    Gracefully,
    /// It ignored the request and was killed.
    Killed,
    /// It was told to end, and it is not known whether it has ([`crate::Supervised::terminate`]): the wait for its end gave up. What
    /// belongs to it stays.
    ToldToEnd,
    /// The OS process table (or the process's start time) could not be read: nothing was asked and nothing was ended, and
    /// whether the process runs is not known. Not the same as [`Terminated::Gone`].
    Unknown,
}

/// What ending a tree needs from the OS: the real one ([`RealOs`]), or a process table the tests drive.
pub(crate) trait Os {
    /// A fresh look at the process table.
    fn table(&self) -> Table;
    /// When the process that holds `pid` now started; `None` when no process has it, or when that can't be read ([`Os::exists`]).
    fn start_of(&self, pid: u32) -> Option<StartTime>;
    /// Whether any process has `pid`, also one whose start can't be read.
    fn exists(&self, pid: u32) -> Exists;
    /// Ends the process group `root` led (Unix). Called while the root is still its own process, or gone with no new holder
    /// of its pid: POSIX does not hand a pid on while a process group with that id exists, so a group by that id is still
    /// the root's (helpers that outlived it included). Nothing on Windows, where every member is ended by identity.
    fn end_group(&self, root: ProcessId) -> GroupEnd;
    /// Ends `pid` at once, whoever holds it. Only [`Os::end`] calls it, right after the identity check.
    fn kill_pid(&self, pid: u32) -> bool;
    /// Ends `id` if its pid still belongs to it. Windows overrides this with a check and a kill on one process handle,
    /// which leaves no gap between the two.
    fn end(&self, id: ProcessId) -> Ending {
        check_then_kill(self, id)
    }
    /// The programs and parent pids of the running processes, for the log lines of what is ended ([`Names`]).
    fn names(&self) -> Names {
        Names::default()
    }
    /// The group of a guarded child of this process and the keeper that leads it (Unix, [`crate::guardian`]): such a child
    /// does not lead its group, so its group is ended through the keeper and never signalled by the child's pid.
    fn pinned_group(&self, _root: ProcessId) -> Option<(u32, ProcessId)> {
        None
    }
    /// Ends `group` while `keeper` still leads it ([`end_pinned_group`]), and says who is left of it either way.
    fn end_pinned(&self, _group: u32, _keeper: ProcessId) -> GroupEnd {
        Leftover::Nobody.into()
    }
    /// Whether `root` was a guarded child that has been released: its group was never its own pid's (Unix).
    fn was_guarded(&self, _root: ProcessId) -> bool {
        false
    }
}

/// `pid -> (program name, parent pid)` of the running processes, from one look at the process list, read just before
/// processes are ended. For log lines only (ER-27: the next stranger ended names its killer): bare pids from a list,
/// which nothing acts on.
pub(crate) type Names = std::collections::HashMap<u32, (String, Option<u32>)>;

/// How many ancestors a log line names: enough to reach the job or test that started the process.
const CHAIN_DEPTH: usize = 6;

/// One look at the process list for [`Names`]: names and parent pids only (no memory, command lines or times), empty when
/// the table cannot be read.
#[expect(
    clippy::disallowed_methods,
    reason = "names a parent chain in a log line only (chain_text); nothing is counted, followed for a decision or ended"
)]
fn read_names() -> Names {
    usage::note_table_read();
    let Some(mut sys) = usage::new_system_with(sysinfo::System::new) else {
        return Names::default();
    };
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes()
        .iter()
        .filter(|(_, p)| p.thread_kind().is_none())
        .map(|(pid, p)| {
            (
                pid.as_u32(),
                (
                    p.name().to_string_lossy().into_owned(),
                    p.parent().map(Pid::as_u32),
                ),
            )
        })
        .collect()
}

/// `pid 1234 "nextest.exe" <- 1200 "cargo.exe" <- 900 "bash.exe"`: a process and its parent chain, nearest first, as
/// `names` showed them; a pid the list did not show is named `?` and ends the chain. Bounded by [`CHAIN_DEPTH`] and by
/// cycles.
pub(crate) fn chain_text(pid: u32, names: &Names) -> String {
    let mut out = String::new();
    let mut seen = std::collections::HashSet::new();
    let mut next = Some(pid);
    while let Some(p) = next.filter(|p| seen.insert(*p) && seen.len() <= CHAIN_DEPTH + 1) {
        if !out.is_empty() {
            out.push_str(" <- ");
        }
        match names.get(&p) {
            Some((name, parent)) => {
                out.push_str(&format!("{p} {name:?}"));
                next = *parent;
            }
            None => {
                out.push_str(&format!("{p} ?"));
                next = None;
            }
        }
    }
    format!("pid {out}")
}

/// Logs what ending `id` found, with its program and parent chain (`names`, read before the end): `tree` names the root
/// whose tree it was ended with. A process ended is logged at info, so a diagnostic bundle (or a CI log with a logger)
/// shows who ended what; a skipped or refused one is a warning.
pub(crate) fn log_ending(id: ProcessId, tree: Option<ProcessId>, e: Ending, names: &Names) {
    let of = tree
        .filter(|r| *r != id)
        .map_or_else(String::new, |r| format!(" (tree of {r})"));
    let chain = chain_text(id.pid(), names);
    match e {
        Ending::Ended => log::info!("Ended {id}{of}: {chain}"),
        Ending::Gone => log::debug!("{id}{of} was gone before it was ended"),
        Ending::NotOurs(now) => {
            warn_not_ours(id, now);
            log::warn!("{id}{of} not ended; the pid's holder now: {chain}");
        }
        Ending::Refused => log::warn!("Could not end {id}{of}: the system refused; {chain}"),
    }
}

/// Ends `id` if the start time of its pid's holder is still its own: the check, then the kill (a gap of microseconds on
/// macOS; Linux closes it with a pidfd, Windows with a handle).
fn check_then_kill<O: Os + ?Sized>(os: &O, id: ProcessId) -> Ending {
    let h = holder(id, os.start_of(id.pid()));
    let sent = h == Holder::Same && os.kill_pid(id.pid());
    Ending::of(h, sent)
}

/// The operating system.
pub(crate) struct RealOs;

impl Os for RealOs {
    fn table(&self) -> Table {
        usage::snapshot()
    }

    fn start_of(&self, pid: u32) -> Option<StartTime> {
        crate::sys::start_time(pid)
    }

    fn exists(&self, pid: u32) -> Exists {
        crate::sys::pid_exists(pid)
    }

    fn names(&self) -> Names {
        read_names()
    }

    #[cfg(unix)]
    fn end_group(&self, root: ProcessId) -> GroupEnd {
        end_whole_group(root.pid(), Some(root))
    }

    #[cfg(not(unix))]
    fn end_group(&self, _root: ProcessId) -> GroupEnd {
        Leftover::Nobody.into()
    }

    fn kill_pid(&self, pid: u32) -> bool {
        #[cfg(unix)]
        {
            crate::sys::signal_pid(pid, crate::sys::SIGKILL)
        }
        #[cfg(not(unix))]
        {
            let _: u32 = pid;
            false
        }
    }

    #[cfg(unix)]
    fn pinned_group(&self, root: ProcessId) -> Option<(u32, ProcessId)> {
        crate::guardian::pinned(root)
    }

    #[cfg(unix)]
    fn end_pinned(&self, group: u32, keeper: ProcessId) -> GroupEnd {
        end_pinned_group(group, keeper)
            .unwrap_or_else(|| left_in(group, Some(keeper), ProcessId::of))
    }

    #[cfg(unix)]
    fn was_guarded(&self, root: ProcessId) -> bool {
        crate::guardian::was_guarded(root)
    }

    #[cfg(windows)]
    fn end(&self, id: ProcessId) -> Ending {
        crate::sys::end_if(id)
    }

    #[cfg(target_os = "linux")]
    fn end(&self, id: ProcessId) -> Ending {
        crate::sys::signal_by_pidfd(id, crate::sys::SIGKILL)
            .unwrap_or_else(|| check_then_kill(self, id))
    }
}

/// The operating system with one look at the table and at the names, taken once and shared by several tree ends (a scope's
/// end: N members cost two reads, not 2N; ER-20). The look is taken before anything is ended, as each single end does; a pid
/// handed on since is still caught by the identity check of each end.
pub(crate) struct OnceRead {
    table: Table,
    names: Names,
}

impl OnceRead {
    /// Reads the table and the names now.
    pub(crate) fn now() -> OnceRead {
        OnceRead {
            table: usage::snapshot(),
            names: read_names(),
        }
    }
}

impl Os for OnceRead {
    fn table(&self) -> Table {
        self.table.clone()
    }

    fn start_of(&self, pid: u32) -> Option<StartTime> {
        RealOs.start_of(pid)
    }

    fn exists(&self, pid: u32) -> Exists {
        RealOs.exists(pid)
    }

    fn end_group(&self, root: ProcessId) -> GroupEnd {
        RealOs.end_group(root)
    }

    fn kill_pid(&self, pid: u32) -> bool {
        RealOs.kill_pid(pid)
    }

    fn end(&self, id: ProcessId) -> Ending {
        RealOs.end(id)
    }

    fn names(&self) -> Names {
        self.names.clone()
    }

    fn pinned_group(&self, root: ProcessId) -> Option<(u32, ProcessId)> {
        RealOs.pinned_group(root)
    }

    fn end_pinned(&self, group: u32, keeper: ProcessId) -> GroupEnd {
        RealOs.end_pinned(group, keeper)
    }

    fn was_guarded(&self, root: ProcessId) -> bool {
        RealOs.was_guarded(root)
    }
}

/// [`kill_tree`] over a shared look ([`OnceRead`]).
pub(crate) fn kill_tree_with(os: &dyn Os, root: ProcessId) -> TreeEnding {
    let signalled = kill_tree_on(os, root, false, None);
    let programs = signalled.programs.clone();
    let unread = signalled.unlisted();
    let left = signalled.left_after(None);
    left.clone().logged(&format!("the tree of {root}"));
    TreeEnding {
        programs,
        left,
        unread,
    }
}

/// What ending a tree found.
#[derive(Debug)]
pub struct TreeEnding {
    /// Each process of the tree, root first.
    pub programs: Vec<(ProcessId, Ending)>,
    /// See [`TreeEnding::left`].
    left: Leftover,
    /// See [`TreeEnding::unread`].
    unread: Option<String>,
}

impl TreeEnding {
    /// Who still ran of the tree and of the root's group, a moment after they were ended. [`kill_tree`] has written the warning about it, so
    /// this is only for a caller that does something with the answer.
    pub fn left(self) -> Leftover {
        self.left
    }

    /// Why nobody knows whether the tree or the root's group had more programs: a list could not be read, or whose it is. A program that was
    /// not in a list may never have been told to end, however long one waits. [`TreeEnding::left`] mixes this with what was only true a
    /// moment after the end.
    pub fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }
}

/// What the end of a group found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupEnd {
    /// Who was left of it.
    pub(crate) left: Leftover,
    /// Why it is not known who was in it.
    pub(crate) unread: Option<String>,
}

/// The end of a group whose programs could be listed.
impl From<Leftover> for GroupEnd {
    fn from(left: Leftover) -> GroupEnd {
        GroupEnd { left, unread: None }
    }
}

/// A tree whose programs were just sent their end.
#[derive(Debug)]
pub(crate) struct Signalled {
    /// Each process of the tree, root first.
    pub(crate) programs: Vec<(ProcessId, Ending)>,
    /// What the end of the root's process group found.
    group: GroupEnd,
    /// Not known when nobody could say who was below the root: no end of a group answers for one that had left it.
    unread: Leftover,
}

impl Signalled {
    /// See [`TreeEnding::unread`].
    fn unlisted(&self) -> Option<String> {
        let tree = match &self.unread {
            Leftover::NotKnown(why) => Some(why.clone()),
            Leftover::Nobody | Leftover::Programs(..) => None,
        };
        let both = [tree, self.group.unread.clone()];
        let why: Vec<String> = both.into_iter().flatten().collect();
        (!why.is_empty()).then(|| why.join("; "))
    }

    /// Who still runs of it. It looks now, and waits for a moment while somebody does. `held` is what the end of the group or job that held
    /// the tree said, if there was one after this: it is newer.
    ///
    /// The end of a group has the last word on it. Those it names may have ended since, and may have started others first.
    pub(crate) fn left_after(self, held: Option<Leftover>) -> Leftover {
        // A gone one too: that is also the answer for a start time that could not be read.
        let ours = |e: &Ending| !matches!(e, Ending::NotOurs(_));
        let ids = self.programs.iter().filter(|(_, e)| ours(e));
        let left = Leftover::of(&ids.map(|(id, _)| *id).collect::<Vec<_>>());
        left.and(held.unwrap_or(self.group.left)).and(self.unread)
    }
}

impl IntoIterator for TreeEnding {
    type Item = (ProcessId, Ending);
    type IntoIter = std::vec::IntoIter<(ProcessId, Ending)>;

    fn into_iter(self) -> Self::IntoIter {
        self.programs.into_iter()
    }
}

/// Ends `root` and the processes below it, each by identity: every process is ended only if its pid still belongs to it
/// when its turn comes (ending the root ends its children too, and Windows hands their pids on at once; ADR 0033). A pid
/// that names another process by then is skipped, and a kill the OS refused is reported; both are logged.
///
/// The tree is `members` when given (a Windows job's members, identified through a handle each: no parent pid is followed)
/// and otherwise read from one look at the process table, following parent pids by age ([`usage::descendants`]).
/// `root_is_ours`: the root is a child of this process that has not been reaped, so its pid cannot have been handed on
/// (its start time may no longer be readable once it exited).
pub(crate) fn kill_tree_on(
    os: &dyn Os,
    root: ProcessId,
    root_is_ours: bool,
    members: Option<Vec<ProcessId>>,
) -> Signalled {
    let kids = match members {
        Some(m) => Some(m.into_iter().filter(|p| p.pid() != root.pid()).collect()),
        None => usage::descendants_by(&os.table(), root, root_is_ours, &|root| {
            number_by(root, &|pid| os.start_of(pid), &|pid| os.exists(pid))
        }),
    };
    let unread = match &kids {
        Some(_) => Leftover::Nobody,
        None => Leftover::NotKnown(format!(
            "who runs below process {}: the list of processes could not be read, or who has that number now",
            root.pid()
        )),
    };
    let kids: Vec<ProcessId> = kids.unwrap_or_default();
    // Read before anything is ended, while the processes still run.
    let names = os.names();
    let mut out = Vec::with_capacity(kids.len() + 1);
    let root_holder = if root_is_ours {
        Holder::Same
    } else {
        holder(root, os.start_of(root.pid()))
    };
    // A guarded child does not lead its group: its group is ended through the keeper that leads it, never signalled by the
    // child's pid, which after the child is reaped can belong to a stranger's group (rule 53; review round 3).
    let pinned = os.pinned_group(root);
    let mut group = pinned.map_or(Leftover::Nobody.into(), |(group, keeper)| {
        os.end_pinned(group, keeper)
    });
    // A released guarded child (a caller held its identity past the release) never had its own group either.
    let own_group = pinned.is_none() && !os.was_guarded(root);
    match root_holder {
        Holder::Same => {
            if own_group {
                group = os.end_group(root);
            }
            out.push((root, os.end(root)));
        }
        Holder::Gone => {
            if own_group {
                group = os.end_group(root);
            }
            out.push((root, Ending::Gone));
        }
        h @ Holder::Other(_) => out.push((root, Ending::of(h, false))),
    }
    out.extend(kids.into_iter().map(|kid| (kid, os.end(kid))));
    for (id, e) in &out {
        log_ending(*id, Some(root), *e, &names);
    }
    Signalled {
        programs: out,
        group,
        unread,
    }
}

/// The most looks at what is ended while nothing changes: the pauses add up to 0.9 s. A program that got its signal needs processor time to
/// end. Measured on macOS with 48 chains of programs at once, load 60 to 170 (25 December 2026): in 7,680 ends nothing changed for 16 looks
/// and 920 ms at most. The bound of 16 looks that stood here failed 2 of 3,840. On Windows 240 jobs with 1,200 programs, `du` among them, were
/// empty after 5 ms at most, idle and with every processor in use (run 13096, 29 December 2026).
pub(crate) const LOOKS: u64 = 64;

/// The most looks at a group that keeps changing, so that a program that starts others without an end can't hold up its own end. Measured on
/// macOS with 24 such programs at once (25 December 2026): 480 ends needed 5 signals in the middle and 28 at most.
#[cfg(unix)]
const MOST_LOOKS: u64 = 500;

/// The pause after look number `look`, the first being 0.
pub(crate) fn pause_of(look: u64) -> Duration {
    Duration::from_millis(look.min(16))
}

/// What a look at a group that is being ended found.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// Nobody is left, for good.
    Over,
    /// Somebody is left, and it isn't the same as at the look before.
    Changed,
    /// Nothing has changed, or the system didn't say.
    Same,
}

/// One pid that the system lists in a group.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listed {
    /// This process, which runs.
    Runs(ProcessId),
    /// This process, which has ended and waits to be collected.
    Ended(ProcessId),
    /// This process is on its way out: still listed, and nobody any more for who asks for it by number (macOS). It starts nobody, and it may
    /// still hold its files.
    Leaving(ProcessId),
    /// Nobody of the group has this pid any more.
    Gone,
    /// It is in the group, and which process it is cannot be read.
    Unread(u32),
}

#[cfg(unix)]
impl Listed {
    /// Looks at `pid`, which was listed in `group`. `read` is [`ProcessId::of`], or what a test puts in its place.
    fn of(pid: u32, group: u32, read: impl Fn(u32) -> Option<ProcessId>) -> Listed {
        let id = read(pid);
        let ended = id.is_some_and(crate::own::has_ended);
        Listed::judge(pid, group, id, ended, crate::own::group_of(pid))
    }

    /// What the facts about `pid` mean: which process it is, whether that has ended, and the group that the system finds it in.
    fn judge(pid: u32, group: u32, id: Option<ProcessId>, ended: bool, now: Option<u32>) -> Listed {
        match (id, now) {
            (Some(id), Some(now)) if now == group && !ended => Listed::Runs(id),
            (None, Some(now)) if now == group => Listed::Unread(pid),
            // The pid is another program's by now.
            (_, Some(now)) if now != group => Listed::Gone,
            (Some(id), None) if !ended => Listed::Leaving(id),
            (Some(id), _) => Listed::Ended(id),
            (None, _) => Listed::Gone,
        }
    }
}

/// What the looks at a group have seen so far.
#[cfg(unix)]
#[derive(Default)]
struct Seen {
    /// Who has ended. One that ended only now may have started another first, which the list that named it doesn't have yet.
    ended: std::collections::BTreeSet<ProcessId>,
    /// Who ran at the last look.
    running: Vec<ProcessId>,
}

#[cfg(unix)]
impl Seen {
    /// Takes in a new look. A group is over once whoever is listed had ended before that look. One that cannot be read is no change, and
    /// not over either. A system that doesn't answer (`None`) lists nobody, which is not "over".
    fn look(&mut self, listed: Option<Vec<Listed>>) -> Look {
        let Some(listed) = listed else {
            return Look::Same;
        };
        let (mut running, mut news, mut unread) = (Vec::new(), false, false);
        for one in listed {
            match one {
                Listed::Ended(id) => news |= self.ended.insert(id),
                Listed::Runs(id) | Listed::Leaving(id) => running.push(id),
                Listed::Gone => news = true,
                Listed::Unread(_) => unread = true,
            }
        }
        running.sort_unstable();
        news |= running != self.running;
        self.running = running;
        match (news, self.running.is_empty() && !unread) {
            (true, _) => Look::Changed,
            (false, true) => Look::Over,
            (false, false) => Look::Same,
        }
    }
}

/// Signals a group with `signal`, again and again until `look` says that it is over. macOS copies the list of a group's members and
/// signals them afterwards (`pgrp_iterate` in xnu's `kern_proc.c`), so a program that is being started at that moment is missed, and only
/// the next signal reaches it. Linux ends such a start itself (`copy_process` in `kernel/fork.c`). A process that got the signal stays for a
/// moment, so each look waits a little longer than the one before. On a busy machine a program that keeps starting others is missed many times
/// in a row, so only looks without a change count as useless. False when somebody was left at the last look.
#[cfg(unix)]
fn end_until(
    mut look: impl FnMut() -> Look,
    mut signal: impl FnMut(),
    mut pause: impl FnMut(Duration),
) -> bool {
    let mut same = 0;
    for _ in 0..MOST_LOOKS {
        match look() {
            Look::Over => return true,
            Look::Changed => same = 0,
            Look::Same if same == LOOKS => break,
            Look::Same => {}
        }
        signal();
        pause(pause_of(same));
        same += 1;
    }
    false
}

/// Whose the number of a group is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Number {
    /// The group's, as long as it has a member or its leader isn't reaped.
    Its,
    /// Another process's by now, so the group is over.
    Others,
    /// Somebody has it whose start can't be read: the leader, or a stranger who may lead a group of his own. Nobody there gets a signal
    /// (rule 53).
    NotKnown,
}

/// Whose the number is that `leader` had. `now` is who has it as far as that can be read, `there` whether anybody has it. `leader` is `None`
/// for a child that isn't reaped and whose start time couldn't be read: nobody else can have its number.
pub(crate) fn whose(
    leader: Option<ProcessId>,
    now: Option<ProcessId>,
    there: impl FnOnce() -> crate::sys::Exists,
) -> Number {
    match (leader, now) {
        (None, _) => Number::Its,
        (Some(led), Some(now)) if now == led => Number::Its,
        (Some(_), Some(_)) => Number::Others,
        // The system hands out no number that a group still has.
        (Some(_), None) if there() == crate::sys::Exists::No => Number::Its,
        (Some(_), None) => Number::NotKnown,
    }
}

/// Whose the number of `leader` is now, and who has it as far as that can be read. The system is asked here, for the children of a program
/// that has ended ([`usage::descendants`]) and for the members of a group ([`crate::own::members`]).
pub(crate) fn number_now(leader: ProcessId) -> (Number, Option<ProcessId>) {
    number_by(leader, &crate::sys::start_time, &crate::sys::pid_exists)
}

/// [`number_now`] with `start_of` for when the holder of a number started and `there` for whether it has one.
pub(crate) fn number_by(
    leader: ProcessId,
    start_of: &dyn Fn(u32) -> Option<StartTime>,
    there: &dyn Fn(u32) -> Exists,
) -> (Number, Option<ProcessId>) {
    let pid = leader.pid();
    let now = start_of(pid).map(|s| ProcessId::new(pid, s));
    (whose(Some(leader), now, || there(pid)), now)
}

/// Ends the process group `group`, which `leader` leads or led ([`whose`]), until nobody is left, and says who is.
#[cfg(unix)]
pub(crate) fn end_whole_group(group: u32, leader: Option<ProcessId>) -> GroupEnd {
    end_group_read(group, leader, ProcessId::of)
}

/// [`end_whole_group`] with `read` for who has the number of the group.
#[cfg(unix)]
fn end_group_read(
    group: u32,
    leader: Option<ProcessId>,
    read: impl Fn(u32) -> Option<ProcessId>,
) -> GroupEnd {
    let number = || whose(leader, read(group), || crate::sys::pid_exists(group));
    let mut seen = Seen::default();
    let look = || {
        if number() == Number::Others {
            return Look::Over;
        }
        let listed = crate::sys::group_pids(group);
        seen.look(listed.map(|pids| {
            pids.into_iter()
                .map(|p| Listed::of(p, group, ProcessId::of))
                .collect()
        }))
    };
    let done = end_until(
        look,
        || {
            // Asked right before it. Whether it reached somebody is what the next look says.
            if number() == Number::Its {
                crate::sys::signal_group(group, crate::sys::SIGKILL);
            }
        },
        // pace: an ended process leaves within a moment; LOOKS bounds the wait
        std::thread::sleep,
    );
    if done {
        return Leftover::Nobody.into();
    }
    match left_in(group, leader, read) {
        end if end.left == Leftover::Nobody => Leftover::NotKnown(format!(
            "process group {group} was never seen empty twice, and nobody was in it at the last look"
        ))
        .into(),
        end => end,
    }
}

/// Who runs in the group `group`, which `leader` leads or led; it signals nobody. `read` is [`ProcessId::of`], or what a test puts in its
/// place.
#[cfg(unix)]
pub(crate) fn left_in(
    group: u32,
    leader: Option<ProcessId>,
    read: impl Fn(u32) -> Option<ProcessId>,
) -> GroupEnd {
    left_among(group, leader, read, || members_of(group))
}

/// [`left_in`] over who is in the group.
#[cfg(unix)]
fn left_among(
    group: u32,
    leader: Option<ProcessId>,
    read: impl Fn(u32) -> Option<ProcessId>,
    members: impl FnOnce() -> Option<Members>,
) -> GroupEnd {
    let mut listed = false;
    let left = left_if_its(group, leader, read, || {
        let members = members();
        listed = members.is_some();
        left_of(group, members)
    });
    let unread = match &left {
        Leftover::NotKnown(why) if !listed => Some(why.clone()),
        _ => None,
    };
    GroupEnd { left, unread }
}

/// `left` says who is left of the group, and it is asked only while the group has its number ([`whose`]).
#[cfg(unix)]
pub(crate) fn left_if_its(
    group: u32,
    leader: Option<ProcessId>,
    read: impl Fn(u32) -> Option<ProcessId>,
    left: impl FnOnce() -> Leftover,
) -> Leftover {
    match whose(leader, read(group), || crate::sys::pid_exists(group)) {
        Number::Its => left(),
        Number::Others => Leftover::Nobody,
        Number::NotKnown => Leftover::NotKnown(format!(
            "pid {group} has the number of its process group, and its start can't be read, so nobody there gets a signal"
        )),
    }
}

/// [`left_in`] for the members that were found.
#[cfg(unix)]
pub(crate) fn left_of(group: u32, members: Option<Members>) -> Leftover {
    let Some(members) = members else {
        return Leftover::NotKnown(format!(
            "the system does not say who is in process group {group}"
        ));
    };
    let open = members.leaving.iter().chain(&members.unread);
    let pids: Vec<String> = open.map(u32::to_string).collect();
    let others = format!(
        "process group {group} still has pid {}, which is on its way out or cannot be read",
        pids.join(", ")
    );
    Leftover::made(members.running, (!pids.is_empty()).then_some(others))
}

/// Who is in a group.
#[cfg(unix)]
#[derive(Debug, Default)]
pub(crate) struct Members {
    /// Those that run.
    pub(crate) running: Vec<ProcessId>,
    /// The pids of those that are on their way out: they start nobody, and may still hold their files.
    pub(crate) leaving: Vec<u32>,
    /// The pids of those that cannot be read: not known to run, and not gone.
    pub(crate) unread: Vec<u32>,
}

/// The processes that run in the group `group`, its leader among them, each by identity; `None` when the system failed to answer.
#[cfg(unix)]
pub(crate) fn members_of(group: u32) -> Option<Members> {
    members_read(group, ProcessId::of)
}

/// [`members_of`] with `read` for [`Listed::of`].
#[cfg(unix)]
fn members_read(group: u32, read: impl Fn(u32) -> Option<ProcessId>) -> Option<Members> {
    let mut members = Members::default();
    for pid in crate::sys::group_pids(group)? {
        match Listed::of(pid, group, &read) {
            Listed::Runs(id) => members.running.push(id),
            Listed::Leaving(_) => members.leaving.push(pid),
            Listed::Unread(_) => members.unread.push(pid),
            Listed::Ended(_) | Listed::Gone => {}
        }
    }
    Some(members)
}

/// Ends the process group `group` while `keeper` (a process that joined the group only to hold its id, see
/// [`crate::guardian`]) is still the process it was and still in it: the id cannot then have been handed to another group
/// (rule 53). `None` when it is not: then nobody was signalled.
#[cfg(unix)]
pub(crate) fn end_pinned_group(group: u32, keeper: ProcessId) -> Option<GroupEnd> {
    let held = keeper.confirmed_running() && crate::sys::group_of(keeper.pid()) == Some(group);
    held.then(|| end_whole_group(group, Some(keeper)))
}

/// Whether the process group `group` still has a member that runs. Only valid once the group cannot gain members, that is
/// after it was SIGKILLed (the guardian's use): a zombie leader whose other threads still run counts as running, but a
/// live group may fork between the look and the answer.
///
/// A zombie, which only waits to be reaped, is not a member that runs: Linux's `kill(-group, 0)` counts it, and where
/// nothing reaps the orphans (a container whose init does not) the answer would stay "yes" for ever. macOS does not count
/// zombies, so there the signal alone answers. On Linux, when the signal says yes, `/proc/*/stat` is read once per pid
/// (group and state together, no sysinfo); an unreadable `/proc` leaves the signal's answer.
#[cfg(unix)]
pub(crate) fn group_exists(group: u32) -> bool {
    let signalled = crate::sys::signal_group(group, 0);
    #[cfg(target_os = "linux")]
    // conformance: dropped-error — an unreadable `/proc` leaves the signal's answer: something runs
    return signalled && group_runs_in_proc(std::path::Path::new("/proc"), group).unwrap_or(true);
    #[cfg(not(target_os = "linux"))]
    signalled
}

/// What `/proc/<pid>/stat` says of a process: its group (field 5), whether it runs, and whether it is a zombie that still
/// has running threads (field 20, `num_threads`, above 1: the leader's zombie state hides them) and so counts as running.
/// Fields are read after the last `)`, since the name (field 2) may hold spaces and parentheses.
///
/// The group is `None` for a process the kernel is releasing: dead (Z or X) with a group of -1. Linux writes -1 for the group
/// and the session (and 0 for the parent and the threads) once it can no longer lock the process's signal handlers
/// (`do_task_stat`, fs/proc/array.c); such a process is in no group and runs nothing. Any other line that does not parse,
/// a negative group on a live state included, is `None`: unknown (ADR 0081).
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(crate) fn parse_group_and_running(stat: &[u8]) -> Option<(Option<u32>, bool)> {
    // Bytes, not text: the name (field 2) can be any bytes, and only the tail after its closing `)` is ASCII.
    let stat = String::from_utf8_lossy(stat);
    let ended = crate::sys::ended_in_stat(&stat)?;
    // After the name: state (3), ppid (4), pgrp (5).
    let group = stat[stat.rfind(')')? + 1..].split_whitespace().nth(2)?;
    let group: i64 = group.parse().ok()?;
    if group < 0 {
        // Released: in no group, and nothing of it runs. A live state with no group is not a known state.
        return ended.then_some((None, false));
    }
    Some((Some(u32::try_from(group).ok()?), !ended))
}

/// Whether a process under `proc_root` is in `group` and runs. `None` when nothing is known: `proc_root` cannot be listed
/// to its end or lists no pid at all. A process whose stat is gone (`NotFound`, or `ESRCH` as `/proc` says for a process that ended
/// while it was read) ended and is not in the group; a stat that exists but cannot be read or parsed is a process of unknown
/// state and counts as running (unknown is never read as gone, ADR 0081).
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(crate) fn group_runs_in_proc(proc_root: &std::path::Path, group: u32) -> Option<bool> {
    let runs = std::fs::read_dir(proc_root).and_then(|all| group_runs_among(all, group));
    match runs {
        Ok(runs) => runs,
        Err(why) => {
            log::warn!(
                "Whether group {group} still runs is not known, so it counts as running: {}: {why}",
                proc_root.display()
            );
            None
        }
    }
}

/// [`group_runs_in_proc`] over the entries: one that can't be read may be a member, so it is the error of the whole.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn group_runs_among(
    entries: impl Iterator<Item = std::io::Result<std::fs::DirEntry>>,
    group: u32,
) -> std::io::Result<Option<bool>> {
    let mut seen = false;
    let mut runs = false;
    for e in entries {
        let e = e?;
        let numeric = e
            .file_name()
            .to_str()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !numeric {
            continue;
        }
        seen = true;
        match std::fs::read(e.path().join("stat")) {
            Ok(bytes) => match parse_group_and_running(&bytes) {
                Some((g, r)) => runs |= g == Some(group) && r,
                None => runs = true,
            },
            Err(err)
                if err.kind() == std::io::ErrorKind::NotFound
                    || err.raw_os_error() == Some(libc::ESRCH) => {}
            // conformance: dropped-error — one that cannot be read counts as running, so nothing is taken for ended
            Err(_) => runs = true,
        }
    }
    Ok(seen.then_some(runs))
}

/// Ends `root` and everything below it. A child started by this crate runs in a process group (Unix) that is ended as a whole:
/// a guarded child's group through the keeper that leads it, while that keeper is still the process recorded (the child's own
/// pid is then never signalled as a group: after the child is reaped it may name a stranger's group, rule 53); an unguarded
/// child's own group while the root is still the process `root` names (or is gone with no new holder of its pid); every
/// process of the tree is then ended by identity, so a pid handed on since the tree was read is left alone (ADR 0033).
/// Windows ends each process through a handle after checking its creation time (never `taskkill /T`, which follows parent
/// pids). Safe to call for a process that is already gone. Returns what it found for each process, root first.
pub fn kill_tree(root: ProcessId) -> TreeEnding {
    before_ending(root);
    kill_tree_with(&RealOs, root)
}

/// Ends the process group led by `pid`, a child of this process that has not been reaped and whose start time could not
/// be read (so no [`ProcessId`] exists): an unreaped child is ours by definition, its pid cannot have been handed on, and
/// its group is what it started (ADR 0033 decision 4). Not for a child that may have been reaped: its pid may belong to
/// another group by now, and with an identity [`kill_tree`] is the call. Windows has no groups: a child there ends through
/// its handle or job, so this does nothing and says so.
pub fn end_unreaped_group(pid: u32) -> Leftover {
    #[cfg(unix)]
    return end_whole_group(pid, None).left;
    #[cfg(not(unix))]
    Leftover::NotKnown(format!(
        "child {pid} has no readable start time, and Windows no process groups"
    ))
}

/// Every process below `root` (not including it), from a fresh look at the process table; `None` when that isn't known
/// ([`usage::descendants`]).
pub fn descendants_of(root: ProcessId) -> Option<Vec<ProcessId>> {
    usage::descendants(&usage::snapshot(), root)
}

/// Every process below any of `roots`, from one look at the process table; `None` when that isn't known of one of them
/// ([`usage::descendants`]).
pub fn descendants_of_all(roots: &[ProcessId]) -> Option<Vec<ProcessId>> {
    let table = usage::snapshot();
    let below: Option<Vec<_>> = roots
        .iter()
        .map(|root| usage::descendants(&table, *root))
        .collect();
    below.map(|trees| trees.into_iter().flatten().collect())
}

/// Asks one process (not its group, which may contain the caller) to stop: SIGTERM, or a close request on Windows. Only
/// while its pid still belongs to it. Returns whether the request was, or may have been, delivered ([`ask_outcome`]).
pub fn ask(id: ProcessId) -> bool {
    ask_outcome(id) == Ending::Ended
}

/// [`ask`] with what it found: `Ended` when the request was delivered, or may have been (Windows: the `taskkill` that sends it hung and was
/// ended before it said so; the program then gets its time to end by itself, like one that was asked), `Refused` when the process is the one named but the OS
/// did not take the request (Windows: a console process without a window cannot be closed politely; the caller may
/// [`end`] it), `Gone` or `NotOurs` when nothing was sent because the pid is free or was handed on.
pub fn ask_outcome(id: ProcessId) -> Ending {
    before_ending(id);
    #[cfg(target_os = "linux")]
    let (found, sent) = match crate::sys::signal_by_pidfd(id, crate::sys::SIGTERM) {
        Some(Ending::Ended) => (Holder::Same, true),
        Some(Ending::Refused) => (Holder::Same, false),
        Some(Ending::Gone) => (Holder::Gone, false),
        Some(Ending::NotOurs(now)) => (Holder::Other(now), false),
        None => ask_checked(id),
    };
    #[cfg(windows)]
    let (found, sent) = crate::sys::close_request(id);
    #[cfg(not(any(target_os = "linux", windows)))]
    let (found, sent) = ask_checked(id);
    if let Holder::Other(now) = found {
        warn_not_ours(id, now);
    }
    Ending::of(found, sent)
}

/// SIGTERM after the identity check (macOS, and Linux without pidfds).
#[cfg(unix)]
fn ask_checked(id: ProcessId) -> (Holder, bool) {
    let found = holder(id, crate::sys::start_time(id.pid()));
    let sent = found == Holder::Same && crate::sys::signal_pid(id.pid(), crate::sys::SIGTERM);
    (found, sent)
}

#[cfg(not(any(unix, windows)))]
fn ask_checked(id: ProcessId) -> (Holder, bool) {
    (holder(id, crate::sys::start_time(id.pid())), false)
}

/// Whom a stop reached ([`pass_on`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedOn {
    /// Whether `root` got it.
    pub root: bool,
    /// Every process below `root` at that moment, by identity. Once its parents have ended, nothing else leads to one that has left
    /// `root`'s group and does not hear the signal, so the caller ends those that still run. `None`: they could not be read, and only
    /// `root` got the signal.
    pub below: Option<Vec<ProcessId>>,
}

/// Passes `signal` on to `root` and to everything below it, as a terminal does for a whole group, each checked by identity. Windows has
/// no signals: `root` alone gets a close request.
pub fn pass_on(root: ProcessId, signal: i32) -> PassedOn {
    before_ending(root);
    let below = descendants_of_all(&[root]);
    #[cfg(unix)]
    let sent = {
        let send = |id: ProcessId| {
            #[cfg(target_os = "linux")]
            if let Some(end) = crate::sys::signal_by_pidfd(id, signal) {
                return end == Ending::Ended;
            }
            holder(id, crate::sys::start_time(id.pid())) == Holder::Same
                && crate::sys::signal_pid(id.pid(), signal)
        };
        let sent = send(root);
        let others = below.iter().flatten().filter(|id| **id != root);
        others.for_each(|id| {
            send(*id);
        });
        sent
    };
    #[cfg(not(unix))]
    let sent = {
        let _: i32 = signal;
        ask(root)
    };
    PassedOn { root: sent, below }
}

/// Asks the guard for tests whether the running test may end `id`, when that is still the program that holds its pid.
fn before_ending(id: ProcessId) {
    if ProcessId::of(id.pid()) == Some(id) {
        let since = std::time::UNIX_EPOCH + Duration::from_micros(id.started().as_micros());
        paddock_env::test_guard::before_ending(&id, since);
    }
}

/// Ends one process now (SIGKILL, `TerminateProcess`), without touching its group or children, if its pid still belongs
/// to it; a pid handed on is skipped with a warning.
pub fn end(id: ProcessId) -> Ending {
    before_ending(id);
    end_on(&RealOs, id)
}

/// [`end`] on `os`, logged with the program and parent chain of what it ends.
pub(crate) fn end_on(os: &dyn Os, id: ProcessId) -> Ending {
    let names = os.names();
    let e = os.end(id);
    log_ending(id, None, e, &names);
    e
}

/// What is known of a pid: the answer is three-valued because "could not look" is not "gone" (rule 53).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// A running process holds the pid.
    Running,
    /// Nothing runs under the pid (a zombie that only waits to be reaped counts as gone).
    Gone,
    /// The OS process table could not be read, so nothing is known.
    Unknown,
}

impl Presence {
    /// Whether the process might run: false only for [`Presence::Gone`]; `Unknown` counts as running. The decision of every
    /// caller that deletes or starts something on "gone".
    pub fn may_be_alive(self) -> bool {
        self != Presence::Gone
    }
}

/// The three-valued look at `pid` (see [`Presence`]): the process table, corrected by the process object ([`settle`]).
pub fn presence(pid: u32) -> Presence {
    presence_with(pid, sysinfo::System::new, || crate::sys::object(pid))
}

/// [`presence`] over a constructor of the sysinfo `System` and a look at the process object (tests give ones that fail).
pub(crate) fn presence_with(
    pid: u32,
    make: impl FnOnce() -> Result<sysinfo::System, sysinfo::Error>,
    object: impl FnOnce() -> crate::sys::Object,
) -> Presence {
    settle(table_look(pid, make), object)
}

/// What the process table alone says of `pid`.
pub(crate) fn table_look(
    pid: u32,
    make: impl FnOnce() -> Result<sysinfo::System, sysinfo::Error>,
) -> Presence {
    table_looks(&[pid], make)[0]
}

/// [`table_look`] for each of `pids`, in their order, after one refresh of the table for all of them.
pub(crate) fn table_looks(
    pids: &[u32],
    make: impl FnOnce() -> Result<sysinfo::System, sysinfo::Error>,
) -> Vec<Presence> {
    let Some(mut sys) = usage::new_system_with(make) else {
        return vec![Presence::Unknown; pids.len()];
    };
    // conformance: pid-liveness — the table's part of ProcessId::presence: its callers compare the start time of the holder
    let ids: Vec<Pid> = pids.iter().map(|p| Pid::from_u32(*p)).collect();
    // Each once: a pid that stands twice is not read at all (a handed-on pid beside its new holder).
    let mut once = ids.clone();
    once.sort_unstable();
    once.dedup();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&once),
        true,
        ProcessRefreshKind::nothing(),
    );
    let of = |(pid, id): (&u32, &Pid)| {
        let seen = sys.process(*id).map(|p| (p.start_time(), p.status()));
        classify(
            seen,
            || crate::sys::pid_exists(*pid),
            || crate::sys::is_ended(*pid),
        )
    };
    pids.iter().zip(&ids).map(of).collect()
}

/// The table's look, corrected by the process object where the OS has one (Windows). The table is a snapshot and can lag the
/// process: it may still list a process whose object is already signalled, and a process that has ended stays listed and answers
/// `OpenProcess` while any handle to it is open (Microsoft, "Terminating a process"; Raymond Chen, 2018-03-02). So the object's word
/// wins over `Running` and `Unknown`: signalled or absent is `Gone`. A refused look (another user's process) says nothing and
/// leaves the table's answer; a table that says `Gone` is not asked.
pub(crate) fn settle(table: Presence, object: impl FnOnce() -> crate::sys::Object) -> Presence {
    use crate::sys::Object;
    if table == Presence::Gone {
        return Presence::Gone;
    }
    match object() {
        Object::Absent
        | Object::Open {
            signalled: true, ..
        } => Presence::Gone,
        Object::Refused | Object::Open { .. } => table,
    }
}

/// What sysinfo's per-pid refresh means. A process it lists with start time 0 or status Unknown was one it could not read
/// (macOS lists a root process to another user that way): nothing is known of it. One it does not list is gone only when an
/// OS primitive that tells "no such process" from "refused" (`exists`, asked only then) says so: a refused look (Windows
/// drops a process it cannot snapshot) is not an absent process.
pub(crate) fn classify(
    seen: Option<(u64, sysinfo::ProcessStatus)>,
    exists: impl FnOnce() -> crate::sys::Exists,
    ended: impl FnOnce() -> Option<bool>,
) -> Presence {
    match seen {
        // On Linux this is the state of the first thread: whether the program has ended too, the OS's own record says.
        Some((_, sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead)) => match ended() {
            Some(true) => Presence::Gone,
            Some(false) => Presence::Running,
            // It may have been collected since.
            None if exists() == crate::sys::Exists::No => Presence::Gone,
            None => Presence::Unknown,
        },
        Some((0, _) | (_, sysinfo::ProcessStatus::Unknown(_))) => Presence::Unknown,
        Some(_) => Presence::Running,
        None => match exists() {
            crate::sys::Exists::No => Presence::Gone,
            crate::sys::Exists::Refused => Presence::Unknown,
            // Listed nowhere yet answering: sysinfo can drop a live process (macOS), so it is gone only when the OS's own
            // state read says it is a zombie that waits to be reaped. Every other case is not known.
            crate::sys::Exists::Yes if ended() == Some(true) => Presence::Gone,
            crate::sys::Exists::Yes => Presence::Unknown,
        },
    }
}

/// Asks `id` to stop, waits up to `grace` for it, then ends it. For processes that are not our children (the caller
/// checked that the process belongs to it); a child of ours should go through `Supervised::terminate`, which also reaps.
pub fn terminate(id: ProcessId, grace: Duration) -> Terminated {
    terminate_by(id, grace, &ProcessId::presence, &ask)
}

/// [`terminate`] over the look at the process, first and during the grace period, and the polite request (tests give a look
/// that cannot read the process table).
pub(crate) fn terminate_by(
    id: ProcessId,
    grace: Duration,
    look: &dyn Fn(ProcessId) -> Presence,
    ask: &dyn Fn(ProcessId) -> bool,
) -> Terminated {
    match look(id) {
        Presence::Gone => return Terminated::Gone,
        Presence::Unknown => return Terminated::Unknown,
        Presence::Running => {}
    }
    if ask(id) {
        // clock: matter — the time to end after it was asked, and then it is ended
        let end_at = Instant::now() + grace;
        let mut last = None;
        while Instant::now() < end_at {
            let seen = look(id);
            // A process that is dying is for a moment listed nowhere yet still answers (macOS): not known, so look again
            // until the grace ends rather than report either way on one look.
            if seen == Presence::Gone {
                return Terminated::Gracefully;
            }
            last = Some(seen);
            std::thread::sleep(Duration::from_millis(25));
        }
        // The request may have outlasted the grace, so the loop never looked: take one look now. Nothing is ended without a
        // real Running look.
        match last.unwrap_or_else(|| look(id)) {
            Presence::Gone => return Terminated::Gracefully,
            // Still not known when the grace ran out: nothing is ended, and nothing is claimed.
            Presence::Unknown => return Terminated::Unknown,
            Presence::Running => {}
        }
    }
    end(id);
    Terminated::Killed
}

/// The processes whose command line mentions `needle` (leak checks: a throwaway folder name is unique to a run). The
/// identities are read first and the command lines after: a pid handed on between the two keeps the identity of the
/// process that had it first, so ending the result ([`end`]) finds the new holder and leaves it alone.
///
/// `None`: not known, because the process table could not be read. That is not "nobody".
pub fn processes_mentioning(needle: &str) -> Option<Vec<ProcessId>> {
    processes_mentioning_with(needle, sysinfo::System::new)
}

/// [`processes_mentioning`] over a constructor.
pub(crate) fn processes_mentioning_with(
    needle: &str,
    make: impl Fn() -> Result<sysinfo::System, sysinfo::Error>,
) -> Option<Vec<ProcessId>> {
    let what = ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always);
    let (table, sys) = usage::read_with(make, what)?;
    let found = sys
        .processes()
        .iter()
        .filter(|(_, p)| p.cmd().iter().any(|a| a.to_string_lossy().contains(needle)))
        .filter_map(|(pid, _)| usage::identity(&table, pid.as_u32()))
        .collect();
    Some(found)
}

/// Every process whose command line can be read, as its identity (pid and start time) and its command line (the arguments
/// joined by a space). The identities come from one look at the table and the command lines from the next, so a pid handed on
/// between the two keeps the identity of the process that had it first: ending the result ([`end`], [`terminate`]) finds the
/// new holder and leaves it alone. Code that matches command lines and then ends the matches takes this list and nothing else,
/// so it never holds a bare pid (ADR 0033).
///
/// `None`: not known, because the process table could not be read.
pub fn processes_with_command_lines() -> Option<Vec<(ProcessId, String)>> {
    processes_with_command_lines_with(sysinfo::System::new)
}

/// [`processes_with_command_lines`] over a constructor.
pub(crate) fn processes_with_command_lines_with(
    make: impl Fn() -> Result<sysinfo::System, sysinfo::Error>,
) -> Option<Vec<(ProcessId, String)>> {
    let what = ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always);
    let (table, sys) = usage::read_with(make, what)?;
    let listed = sys
        .processes()
        .iter()
        .filter_map(|(pid, p)| {
            let line = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ");
            (!line.is_empty())
                .then(|| usage::identity(&table, pid.as_u32()).map(|id| (id, line)))
                .flatten()
        })
        .collect();
    Some(listed)
}

/// The processes whose program, working folder or command line is inside one of `folders` (a test harness's own folder:
/// everything it started there, also what outlived its parent). Identities are read first and the attributes after, as in
/// [`processes_with_command_lines`]: a pid handed on between the two keeps the identity of the process that had it first,
/// so ending the result ([`kill_tree`]) leaves the new holder alone.
///
/// `None`: not known, because the process table could not be read.
pub fn processes_inside(folders: &[std::path::PathBuf]) -> Option<Vec<ProcessId>> {
    processes_inside_with(folders, sysinfo::System::new)
}

/// [`processes_inside`] over a constructor.
pub(crate) fn processes_inside_with(
    folders: &[std::path::PathBuf],
    make: impl Fn() -> Result<sysinfo::System, sysinfo::Error>,
) -> Option<Vec<ProcessId>> {
    let what = ProcessRefreshKind::nothing()
        .with_exe(sysinfo::UpdateKind::Always)
        .with_cwd(sysinfo::UpdateKind::Always)
        .with_cmd(sysinfo::UpdateKind::Always);
    let (table, sys) = usage::read_with(make, what)?;
    let found = sys
        .processes()
        .iter()
        .filter(|(_, p)| {
            let line = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ");
            is_inside(p.exe(), p.cwd(), &line, folders)
        })
        .filter_map(|(pid, _)| usage::identity(&table, pid.as_u32()))
        .collect();
    Some(found)
}

/// Whether a process with this program, working folder and command line is inside one of `folders`.
pub(crate) fn is_inside(
    exe: Option<&std::path::Path>,
    cwd: Option<&std::path::Path>,
    line: &str,
    folders: &[std::path::PathBuf],
) -> bool {
    folders.iter().any(|f| {
        let under = |q: Option<&std::path::Path>| q.is_some_and(|q| q.starts_with(f));
        let text = f.to_string_lossy();
        under(exe) || under(cwd) || (!text.is_empty() && line.contains(&*text))
    })
}

#[cfg(test)]
mod port_tests {
    use super::*;
    use crate::usage::Row;
    use std::sync::Mutex;

    const fn at(us: u64) -> StartTime {
        StartTime::from_micros(us)
    }

    /// A process table the test drives: `on_group_end` runs when the root's group is ended, the moment the OS hands the
    /// freed pids on.
    struct FakeOs {
        now: Mutex<Table>,
        killed: Mutex<Vec<u32>>,
        groups: Mutex<Vec<u32>>,
        on_group_end: fn(&mut Table),
    }

    fn unchanged(_: &mut Table) {}

    impl FakeOs {
        fn new(rows: &[(u32, Option<u32>, u64)], on_group_end: fn(&mut Table)) -> FakeOs {
            let table = rows
                .iter()
                .map(|&(pid, parent, started)| {
                    (
                        pid,
                        Row {
                            parent,
                            rss: 1,
                            started: Some(at(started)),
                        },
                    )
                })
                .collect();
            FakeOs {
                now: Mutex::new(table),
                killed: Mutex::new(Vec::new()),
                groups: Mutex::new(Vec::new()),
                on_group_end,
            }
        }

        fn running(&self, pid: u32) -> Option<StartTime> {
            self.now.lock().unwrap().get(&pid).and_then(|r| r.started)
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_group_is_empty_once_everyone_listed_had_ended_before() {
        let id = |pid| ProcessId::new(pid, StartTime::from_micros(1));
        let (runs, ended) = (|pid| Listed::Runs(id(pid)), |pid| Listed::Ended(id(pid)));
        let mut seen = Seen::default();
        // Looks in their order: who is listed, whether it has ended, and what that says.
        for (listed, says) in [
            (vec![runs(21), runs(22)], Look::Changed),
            (vec![runs(22), runs(21)], Look::Same),
            // Both have ended, but only now: each may have started another first.
            (vec![ended(21), ended(22)], Look::Changed),
            // One did, and is gone again already; the others wait to be reaped.
            (vec![ended(21), ended(22), Listed::Gone], Look::Changed),
            (vec![ended(21), ended(22)], Look::Over),
            (vec![ended(21), runs(23)], Look::Changed),
            (vec![ended(21), runs(23)], Look::Same),
            (vec![runs(24)], Look::Changed),
            // One on its way out is somebody until it is gone.
            (vec![Listed::Leaving(id(24))], Look::Same),
            (vec![Listed::Leaving(id(24))], Look::Same),
            // One that cannot be read is no news, and it is somebody.
            (vec![runs(24), Listed::Unread(25)], Look::Same),
            (vec![Listed::Unread(25)], Look::Changed),
            (vec![Listed::Unread(25)], Look::Same),
            // The last one is gone; whom it started would be listed by the next look.
            (vec![runs(24)], Look::Changed),
            (vec![], Look::Changed),
            (vec![], Look::Over),
        ] {
            assert_eq!(seen.look(Some(listed.clone())), says, "{listed:?}");
        }
        assert_eq!(seen.look(None), Look::Same, "the system didn't say");
    }

    #[cfg(unix)]
    #[test]
    fn a_group_is_signalled_until_it_is_empty_but_not_without_an_end() {
        // `then` is what every look says before the one that finds the group empty.
        let run = |empty_at: u64, then: Look| {
            let (mut looks, mut signals, mut waited) = (0, 0, Duration::ZERO);
            let done = end_until(
                || {
                    looks += 1;
                    if looks > empty_at { Look::Over } else { then }
                },
                || signals += 1,
                |rest| waited += rest,
            );
            (done, signals, waited)
        };
        assert_eq!(
            run(0, Look::Same),
            (true, 0, Duration::ZERO),
            "nobody there, nobody signalled"
        );
        assert_eq!(run(3, Look::Same), (true, 3, Duration::from_millis(3)));
        assert_eq!(
            run(u64::MAX, Look::Same),
            (false, 64, Duration::from_millis(888))
        );
        // As long as the group changes, the end is getting somewhere.
        assert_eq!(run(400, Look::Changed), (true, 400, Duration::ZERO));
        assert_eq!(run(u64::MAX, Look::Changed), (false, 500, Duration::ZERO));
    }

    /// The end of a group and the look for who is left ask the same function what a listed pid is, so they can't disagree about one that is on
    /// its way out.
    #[cfg(unix)]
    #[test]
    fn a_listed_pid_is_judged_by_its_identity_its_end_and_its_group() {
        let id = ProcessId::new(21, StartTime::from_micros(1));
        let cases = [
            (Some(id), false, Some(7), Listed::Runs(id)),
            (Some(id), true, Some(7), Listed::Ended(id)),
            // On its way out, and a zombie.
            (Some(id), false, None, Listed::Leaving(id)),
            (Some(id), true, None, Listed::Ended(id)),
            // Handed on.
            (Some(id), false, Some(8), Listed::Gone),
            (Some(id), true, Some(8), Listed::Gone),
            (None, false, Some(8), Listed::Gone),
            (None, false, Some(7), Listed::Unread(21)),
            (None, false, None, Listed::Gone),
        ];
        for (known, ended, now, means) in cases {
            let got = Listed::judge(21, 7, known, ended, now);
            assert_eq!(got, means, "{known:?}, ended: {ended}, group: {now:?}");
        }
    }

    /// The number of a group is its own only when the leader still has it or nobody does.
    #[cfg(unix)]
    #[test]
    fn a_number_that_somebody_unknown_has_is_not_the_groups() {
        use crate::sys::Exists::{No, Refused, Yes};
        let id = |micros| Some(ProcessId::new(21, StartTime::from_micros(micros)));
        for (leader, now, there, means) in [
            (id(1), id(1), Yes, Number::Its),
            (id(1), id(2), Yes, Number::Others),
            (id(1), None, No, Number::Its),
            (id(1), None, Yes, Number::NotKnown),
            (id(1), None, Refused, Number::NotKnown),
            (None, None, Yes, Number::Its),
            (None, id(2), Yes, Number::Its),
        ] {
            let got = whose(leader, now, || there);
            assert_eq!(got, means, "{leader:?}, now {now:?}, {there:?}");
        }
    }

    /// Who is left of a group is only "nobody" when everyone listed could be read.
    #[cfg(unix)]
    #[test]
    fn a_member_that_cannot_be_read_or_is_on_its_way_out_is_not_nobody() {
        let id = ProcessId::new(21, StartTime::from_micros(1));
        let left = |running: &[ProcessId], open: &[u32]| {
            let (running, open) = (running.to_vec(), open.to_vec());
            let (leaving, unread) = open.split_at(open.len() / 2);
            let members = Members {
                running,
                leaving: leaving.to_vec(),
                unread: unread.to_vec(),
            };
            left_of(7, Some(members))
        };
        assert_eq!(left(&[], &[]), Leftover::Nobody);
        assert_eq!(left(&[id], &[]), Leftover::Programs(vec![id], None));
        let both = left(&[id], &[25]);
        assert!(
            matches!(&both, Leftover::Programs(run, Some(why)) if *run == [id] && why.contains("pid 25,")),
            "{both:?}"
        );
        for (open, named) in [(&[25][..], "pid 25,"), (&[25, 26], "pid 25, 26,")] {
            let said = left(&[], open);
            assert!(
                matches!(&said, Leftover::NotKnown(why) if why.contains(named)),
                "{said:?}"
            );
        }
        assert!(matches!(left_of(7, None), Leftover::NotKnown(_)));
        // This test's own group, read by one that finds nobody, and as it is.
        let me = std::process::id();
        let group = crate::own::group_of(me).unwrap();
        let blind = members_read(group, |_| None).unwrap();
        assert!(blind.running.is_empty() && blind.unread.contains(&me));
        assert!(matches!(left_of(group, Some(blind)), Leftover::NotKnown(_)));
        let seen = members_of(group).unwrap();
        assert!(seen.running.contains(&ProcessId::of(me).unwrap()) && !seen.unread.contains(&me));
        // A pid that is in another group by now is nobody of this one.
        assert_eq!(Listed::of(me, group + 1, |_| None), Listed::Gone);
    }

    /// One link of a chain is named, and it has ended since: whom it started before that is not known, so this is not "nobody".
    #[test]
    fn a_program_named_by_the_end_of_a_group_stays_named_after_it_ended() {
        let gone = ProcessId::new(std::process::id(), StartTime::from_micros(1));
        assert_eq!(Leftover::of(&[gone]), Leftover::Nobody);
        let ending = |group: Leftover| Signalled {
            programs: Vec::new(),
            group: group.into(),
            unread: Leftover::Nobody,
        };
        let named = || Leftover::Programs(vec![gone], None);
        assert_eq!(ending(named()).left_after(None), named());
        // The group was ended once more, and that end saw it empty.
        assert_eq!(
            ending(named()).left_after(Some(Leftover::Nobody)),
            Leftover::Nobody
        );
        assert_eq!(ending(Leftover::Nobody).left_after(Some(named())), named());
    }

    /// A table with nobody in it was not read: this process is always there.
    #[test]
    fn the_end_of_a_tree_whose_table_could_not_be_read_is_not_known() {
        let os = FakeOs::new(&[], |_| {});
        let ending = kill_tree_on(&os, ProcessId::new(10, at(100)), true, None);
        let left = ending.left_after(None);
        assert!(
            matches!(&left, Leftover::NotKnown(why) if why.contains("list of processes")),
            "{left:?}"
        );
        // With a job's members nobody asks the table.
        let ending = kill_tree_on(&os, ProcessId::new(10, at(100)), true, Some(Vec::new()));
        assert_eq!(ending.left_after(None), Leftover::Nobody);
    }

    /// Which lists could not be read stands apart from who had not ended a moment later.
    #[test]
    fn a_list_that_could_not_be_read_is_told_apart_from_a_slow_end() {
        let root = ProcessId::new(10, at(100));
        // The tree of a table that nobody could read, and one that was read.
        let blind = kill_tree_with(&FakeOs::new(&[], unchanged), root);
        assert!(
            blind
                .unread()
                .is_some_and(|why| why.contains("list of processes")),
            "{blind:?}"
        );
        let read = kill_tree_with(&FakeOs::new(&[(10, None, 100)], unchanged), root);
        assert_eq!(read.unread(), None);
        // A group: who is on its way out was in the list, whoever could not be read was not.
        let ending = |group: GroupEnd| {
            Signalled {
                programs: Vec::new(),
                group,
                unread: Leftover::Nobody,
            }
            .unlisted()
        };
        let slow = Leftover::NotKnown("pid 7 is on its way out".into());
        assert_eq!(ending(slow.clone().into()), None);
        let group = GroupEnd {
            left: slow,
            unread: Some("nobody could list it".into()),
        };
        assert_eq!(ending(group).as_deref(), Some("nobody could list it"));
    }

    #[cfg(unix)]
    #[test]
    fn a_group_that_nobody_could_list_says_so_and_one_with_a_slow_member_does_not() {
        let slow = || Members {
            leaving: vec![21],
            ..Members::default()
        };
        // This process's number is held by nobody else, so the group is judged by its members.
        let me = ProcessId::of(std::process::id()).unwrap();
        let end = |members| left_among(me.pid(), Some(me), ProcessId::of, || members);
        assert!(end(None).unread.is_some());
        let slow = end(Some(slow()));
        assert!(
            matches!(slow.left, Leftover::NotKnown(_)) && slow.unread.is_none(),
            "{slow:?}"
        );
    }

    /// A start time that could not be read says "gone" of a program that runs, so it is asked about once more.
    #[test]
    fn a_program_that_was_taken_for_gone_and_still_runs_is_named() {
        let me = ProcessId::of(std::process::id()).unwrap();
        let ending = |how| Signalled {
            programs: vec![(me, how)],
            group: Leftover::Nobody.into(),
            unread: Leftover::Nobody,
        };
        assert_eq!(
            ending(Ending::Gone).left_after(None),
            Leftover::Programs(vec![me], None)
        );
        // The pid of another process: the one that was to be ended is gone.
        let other = Ending::NotOurs(StartTime::from_micros(1));
        assert_eq!(ending(other).left_after(None), Leftover::Nobody);
    }

    impl Os for FakeOs {
        fn table(&self) -> Table {
            self.now.lock().unwrap().clone()
        }
        fn start_of(&self, pid: u32) -> Option<StartTime> {
            self.running(pid)
        }
        fn exists(&self, pid: u32) -> Exists {
            match self.now.lock().unwrap().contains_key(&pid) {
                true => Exists::Yes,
                false => Exists::No,
            }
        }
        fn end_group(&self, root: ProcessId) -> GroupEnd {
            self.groups.lock().unwrap().push(root.pid());
            (self.on_group_end)(&mut self.now.lock().unwrap());
            Leftover::Nobody.into()
        }
        fn kill_pid(&self, pid: u32) -> bool {
            self.killed.lock().unwrap().push(pid);
            self.now.lock().unwrap().remove(&pid).is_some()
        }
    }

    /// The browser (10), its network service (11) and a renderer (12); ending the browser's group ends all three, and the
    /// OS hands pid 11 to another test's network service (started later) before the tree's own pids are ended one by one.
    fn browser_whose_pid_is_handed_on() -> FakeOs {
        FakeOs::new(
            &[
                (1, None, 1),
                (10, Some(1), 100),
                (11, Some(10), 200),
                (12, Some(10), 300),
            ],
            |t| {
                for pid in [10, 11, 12] {
                    t.remove(&pid);
                }
                t.insert(
                    11,
                    Row {
                        parent: Some(50),
                        rss: 1,
                        started: Some(at(900)),
                    },
                );
            },
        )
    }

    /// Regression (ADR 0033): ending one browser could kill the network service of a browser another test had just started,
    /// because a pid from the snapshot was killed without asking who held it now. (Once suspected of causing the Windows
    /// `ERR_ABORTED` flake; disproved by run 7158.)
    #[test]
    fn a_stale_snapshot_entry_never_kills_the_process_that_holds_its_pid_now() {
        let os = browser_whose_pid_is_handed_on();
        let out = kill_tree_on(&os, ProcessId::new(10, at(100)), true, None).programs;
        assert_eq!(
            os.running(11),
            Some(at(900)),
            "the bystander that now holds pid 11 still runs"
        );
        assert!(
            !os.killed.lock().unwrap().contains(&11),
            "pid 11 was never signalled"
        );
        assert!(
            out.contains(&(ProcessId::new(11, at(200)), Ending::NotOurs(at(900)))),
            "{out:?}"
        );
        assert!(
            out.contains(&(ProcessId::new(12, at(300)), Ending::Gone)),
            "{out:?}"
        );
    }

    /// A guarded child: its group is the keeper's (77), recorded for the root.
    struct Guarded(FakeOs, Mutex<Vec<(u32, ProcessId)>>);

    impl Os for Guarded {
        fn table(&self) -> Table {
            self.0.table()
        }
        fn start_of(&self, pid: u32) -> Option<StartTime> {
            self.0.start_of(pid)
        }
        fn exists(&self, pid: u32) -> Exists {
            self.0.exists(pid)
        }
        fn end_group(&self, root: ProcessId) -> GroupEnd {
            self.0.end_group(root)
        }
        fn kill_pid(&self, pid: u32) -> bool {
            self.0.kill_pid(pid)
        }
        fn pinned_group(&self, root: ProcessId) -> Option<(u32, ProcessId)> {
            (root.pid() == 10).then_some((77, ProcessId::new(77, at(50))))
        }
        fn end_pinned(&self, group: u32, keeper: ProcessId) -> GroupEnd {
            self.1.lock().unwrap().push((group, keeper));
            Leftover::Nobody.into()
        }
    }

    /// Rule 53 (review round 3, P2-1): a guarded root does not lead its group, so its pid is never signalled as a group (after
    /// it is reaped the pid can name a stranger's group); its group is ended through the keeper instead, whether the root
    /// still runs or is gone.
    #[test]
    fn a_guarded_roots_group_is_ended_through_its_keeper_and_never_by_its_pid() {
        let running: &[(u32, Option<u32>, u64)] =
            &[(1, None, 1), (10, Some(1), 100), (12, Some(10), 300)];
        let gone: &[(u32, Option<u32>, u64)] = &[(1, None, 1)];
        for rows in [running, gone] {
            let os = Guarded(FakeOs::new(rows, unchanged), Mutex::new(Vec::new()));
            kill_tree_on(&os, ProcessId::new(10, at(100)), false, None);
            assert!(
                os.0.groups.lock().unwrap().is_empty(),
                "the root's pid was signalled as a group"
            );
            assert_eq!(
                *os.1.lock().unwrap(),
                vec![(77, ProcessId::new(77, at(50)))]
            );
        }
    }

    #[test]
    fn a_live_tree_is_ended_by_identity() {
        let os = FakeOs::new(
            &[
                (1, None, 1),
                (10, Some(1), 100),
                (11, Some(10), 200),
                (12, Some(11), 300),
            ],
            unchanged,
        );
        let out = kill_tree_on(&os, ProcessId::new(10, at(100)), false, None).programs;
        assert!(out.iter().all(|(_, e)| *e == Ending::Ended), "{out:?}");
        assert_eq!(out.len(), 3);
        assert_eq!(os.running(10).or(os.running(11)).or(os.running(12)), None);
    }

    #[test]
    fn a_root_whose_pid_was_handed_on_is_left_alone_with_its_new_children() {
        // The recorded root (started 100) is gone; pid 10 now belongs to a process started at 500 with a child of its own.
        // Only the orphan the old root left (started 200, before the new holder) is ours.
        let os = FakeOs::new(
            &[(10, Some(1), 500), (11, Some(10), 200), (13, Some(10), 600)],
            unchanged,
        );
        let out = kill_tree_on(&os, ProcessId::new(10, at(100)), false, None).programs;
        assert!(
            os.groups.lock().unwrap().is_empty(),
            "the new holder's group is never signalled"
        );
        assert_eq!(
            out[0],
            (ProcessId::new(10, at(100)), Ending::NotOurs(at(500)))
        );
        assert_eq!(out[1..], [(ProcessId::new(11, at(200)), Ending::Ended)]);
        assert_eq!(
            (os.running(10), os.running(13)),
            (Some(at(500)), Some(at(600)))
        );
        // Gone with no new holder: its group (helpers that outlived it) is still its own and is ended.
        let gone = FakeOs::new(&[(11, Some(10), 200), (20, Some(1), 50)], |t| {
            t.remove(&20);
        });
        let out = kill_tree_on(&gone, ProcessId::new(10, at(100)), false, None).programs;
        assert_eq!(
            out,
            [
                (ProcessId::new(10, at(100)), Ending::Gone),
                (ProcessId::new(11, at(200)), Ending::Ended)
            ]
        );
        assert_eq!(gone.running(20), None, "the group was signalled");
    }

    /// Rule 53: the root has ended, and who has its number now can't be read. The one that names the number as its parent may be a stranger's
    /// child: it is left alone and the answer says "not known". The number of a root that isn't collected is nobody else's: its child is ended. The
    /// root itself is ended by its owner's handle, never by a number.
    #[test]
    fn below_a_number_that_somebody_unknown_has_nobody_is_ended() {
        for (uncollected, ended) in [(false, vec![]), (true, vec![11])] {
            let os = FakeOs::new(&[(10, Some(1), 100), (11, Some(10), 200)], unchanged);
            os.now.lock().unwrap().get_mut(&10).unwrap().started = None;
            let end = kill_tree_on(&os, ProcessId::new(10, at(100)), uncollected, None);
            assert_eq!(*os.killed.lock().unwrap(), ended, "{uncollected}");
            let unread = matches!(end.unread, Leftover::NotKnown(_));
            assert_eq!(unread, !uncollected, "{:?}", end.unread);
        }
    }

    #[test]
    fn a_log_line_names_the_program_and_its_parent_chain() {
        let names: Names = [
            (30, ("test.exe".to_string(), Some(20))),
            (20, ("cargo-nextest.exe".to_string(), Some(10))),
            (10, ("bash.exe".to_string(), Some(5))),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            chain_text(30, &names),
            r#"pid 30 "test.exe" <- 20 "cargo-nextest.exe" <- 10 "bash.exe" <- 5 ?"#
        );
        assert_eq!(
            chain_text(99, &names),
            "pid 99 ?",
            "a pid the list did not show"
        );
        let cycle: Names = [
            (1, ("a".to_string(), Some(2))),
            (2, ("b".to_string(), Some(1))),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            chain_text(1, &cycle),
            r#"pid 1 "a" <- 2 "b""#,
            "a cycle ends the chain"
        );
        let long: Names = (1..=20)
            .map(|p| (p, (format!("p{p}"), Some(p + 1))))
            .collect();
        assert_eq!(
            chain_text(1, &long).matches(" <- ").count(),
            CHAIN_DEPTH,
            "bounded"
        );
    }

    #[test]
    fn a_process_is_inside_a_folder_by_its_program_working_folder_or_command_line() {
        let root = std::path::PathBuf::from("/scratch/run-1");
        let folders = [root.clone()];
        let inside = |exe: Option<&str>, cwd: Option<&str>, line: &str| {
            is_inside(
                exe.map(std::path::Path::new),
                cwd.map(std::path::Path::new),
                line,
                &folders,
            )
        };
        assert!(inside(Some("/scratch/run-1/bin/runner"), None, ""));
        assert!(inside(None, Some("/scratch/run-1/work"), "sleep 100"));
        assert!(inside(None, None, "tail -f /scratch/run-1/log"));
        assert!(!inside(Some("/usr/bin/sleep"), Some("/home"), "sleep 100"));
        assert!(
            !inside(Some("/scratch/run-10/x"), None, ""),
            "a sibling folder whose name starts the same is not inside"
        );
        assert!(
            !is_inside(None, None, "anything", &[std::path::PathBuf::new()]),
            "an empty folder matches nothing"
        );
    }

    /// Ending a tree reads the names for its log lines before anything is ended (while the processes still run).
    #[test]
    fn names_for_the_log_are_read_before_the_tree_is_ended() {
        struct Named(FakeOs, Mutex<Option<usize>>);
        impl Os for Named {
            fn table(&self) -> Table {
                self.0.table()
            }
            fn start_of(&self, pid: u32) -> Option<StartTime> {
                self.0.start_of(pid)
            }
            fn exists(&self, pid: u32) -> Exists {
                self.0.exists(pid)
            }
            fn end_group(&self, root: ProcessId) -> GroupEnd {
                self.0.end_group(root)
            }
            fn kill_pid(&self, pid: u32) -> bool {
                self.0.kill_pid(pid)
            }
            fn names(&self) -> Names {
                *self.1.lock().unwrap() = Some(self.0.killed.lock().unwrap().len());
                Names::default()
            }
        }
        let os = Named(
            FakeOs::new(&[(10, Some(1), 100), (11, Some(10), 200)], unchanged),
            Mutex::new(None),
        );
        let out = kill_tree_on(&os, ProcessId::new(10, at(100)), false, None).programs;
        assert_eq!(*os.1.lock().unwrap(), Some(0), "read before the first kill");
        assert!(out.iter().all(|(_, e)| *e == Ending::Ended), "{out:?}");
        let single = Named(
            FakeOs::new(&[(12, Some(1), 300)], unchanged),
            Mutex::new(None),
        );
        assert_eq!(end_on(&single, ProcessId::new(12, at(300))), Ending::Ended);
        assert_eq!(*single.1.lock().unwrap(), Some(0));
    }

    /// Windows: the job's member list is the tree; no table is read and no parent pid followed, so a stranger that claims the
    /// root as its parent is left alone.
    #[test]
    fn a_job_member_list_is_the_tree() {
        let os = FakeOs::new(
            &[
                (1, None, 1),
                (10, Some(1), 100),
                (11, Some(10), 200),
                (12, Some(10), 300),
            ],
            unchanged,
        );
        let members = vec![ProcessId::new(10, at(100)), ProcessId::new(11, at(200))];
        let out = kill_tree_on(&os, ProcessId::new(10, at(100)), true, Some(members)).programs;
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(os.running(12), Some(at(300)), "not a member: not ended");
        assert_eq!(os.running(11), None);
    }

    /// Whoever ends a tree and does not look at the answer still leaves the warning, and whoever looks gets the same answer.
    #[test]
    fn a_program_that_a_tree_s_end_leaves_is_in_the_log_also_when_nobody_asks() {
        let me = ProcessId::of(std::process::id()).unwrap();
        /// Its group's end names this one as left, or nobody.
        struct Leaves(Leftover);
        impl Os for Leaves {
            fn table(&self) -> Table {
                let me = Row {
                    parent: None,
                    rss: 1,
                    started: Some(at(1)),
                };
                Table::from([(std::process::id(), me)])
            }
            fn start_of(&self, _: u32) -> Option<StartTime> {
                None
            }
            fn exists(&self, _: u32) -> Exists {
                Exists::No
            }
            fn end_group(&self, _: ProcessId) -> GroupEnd {
                self.0.clone().into()
            }
            fn kill_pid(&self, _: u32) -> bool {
                unreachable!("the root is gone")
            }
        }
        // The system is asked about it too. Windows rounds a number down to one of four, so 5 would be its own process 4, which nobody may
        // look at. No system gives out a number as high as this one.
        let gone = ProcessId::new(1 << 30, at(1));
        let warnings = |left: Leftover, asks: bool| {
            crate::testchild::log_lines();
            let ending = kill_tree_with(&Leaves(left.clone()), gone);
            if asks {
                assert_eq!(ending.left(), left);
            }
            let lines = crate::testchild::log_lines();
            lines
                .into_iter()
                .filter(|l| l.starts_with("WARN"))
                .collect::<Vec<_>>()
        };
        for asks in [false, true] {
            let said = warnings(Leftover::Programs(vec![me], None), asks);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(
                said[0].contains(&me.to_string()) && said[0].contains(&gone.to_string()),
                "{said:?}"
            );
            assert_eq!(warnings(Leftover::NotKnown("why".into()), asks).len(), 1);
            assert_eq!(warnings(Leftover::Nobody, asks), [""; 0]);
        }
    }

    #[test]
    fn a_refused_kill_is_reported() {
        struct Stubborn;
        impl Os for Stubborn {
            fn table(&self) -> Table {
                Table::new()
            }
            fn start_of(&self, _: u32) -> Option<StartTime> {
                Some(at(1))
            }
            fn exists(&self, _: u32) -> Exists {
                Exists::Yes
            }
            fn end_group(&self, _: ProcessId) -> GroupEnd {
                Leftover::Nobody.into()
            }
            fn kill_pid(&self, _: u32) -> bool {
                false
            }
        }
        assert_eq!(
            kill_tree_on(&Stubborn, ProcessId::new(5, at(1)), false, None).programs,
            [(ProcessId::new(5, at(1)), Ending::Refused)]
        );
    }
}

#[cfg(test)]
mod presence_tests {
    use super::*;
    use crate::sys::{self, Exists};
    use std::process::{Child, Stdio};

    #[test]
    fn what_sysinfo_could_not_read_is_unknown_and_only_proof_of_absence_is_gone() {
        use sysinfo::ProcessStatus::{Run, Unknown as Unk, Zombie};
        let never = || -> Exists { panic!("a listed process needs no second look") };
        let nor = || -> Option<bool> { panic!("a listed process needs no second look") };
        assert_eq!(classify(Some((5, Run)), never, nor), Presence::Running);
        assert_eq!(
            classify(Some((0, Run)), never, nor),
            Presence::Unknown,
            "start 0"
        );
        assert_eq!(
            classify(Some((5, Unk(0))), never, nor),
            Presence::Unknown,
            "status Unknown"
        );
        assert_eq!(classify(Some((0, Unk(0))), never, nor), Presence::Unknown);
        // The state of its first thread: whether the program has ended too is asked.
        let zombie = |ended, exists| classify(Some((5, Zombie)), || exists, || ended);
        assert_eq!(zombie(Some(true), Exists::Yes), Presence::Gone);
        assert_eq!(zombie(Some(false), Exists::Yes), Presence::Running);
        assert_eq!(zombie(None, Exists::Yes), Presence::Unknown);
        assert_eq!(zombie(None, Exists::Refused), Presence::Unknown);
        assert_eq!(zombie(None, Exists::No), Presence::Gone, "collected since");
        assert_eq!(
            classify(None, || Exists::No, nor),
            Presence::Gone,
            "no such process"
        );
        assert_eq!(classify(None, || Exists::Refused, nor), Presence::Unknown);
    }

    /// The table lists a process whose object says it has ended (Windows lags: CI run 11747, job 87215): the object's word wins,
    /// over a table that says running and over one that cannot say. A refused look (another user's process) is no answer and is
    /// never "gone"; a table that says gone is not asked again.
    #[test]
    fn a_process_the_table_lists_but_its_object_says_ended_is_gone() {
        use crate::StartTime;
        use crate::sys::Object;
        let open = |signalled| Object::Open {
            started: Some(StartTime::from_micros(5)),
            signalled,
        };
        let never = || -> Object { panic!("a pid the table says is gone needs no second look") };
        assert_eq!(settle(Presence::Running, || open(true)), Presence::Gone);
        assert_eq!(settle(Presence::Unknown, || open(true)), Presence::Gone);
        assert_eq!(settle(Presence::Running, || open(false)), Presence::Running);
        assert_eq!(settle(Presence::Unknown, || open(false)), Presence::Unknown);
        assert_eq!(settle(Presence::Running, || Object::Absent), Presence::Gone);
        assert_eq!(
            settle(Presence::Running, || Object::Refused),
            Presence::Running
        );
        assert_eq!(
            settle(Presence::Unknown, || Object::Refused),
            Presence::Unknown
        );
        assert_eq!(settle(Presence::Gone, never), Presence::Gone);
        // The same through the whole look at a pid the table lists (this process).
        let me = std::process::id();
        assert_eq!(
            presence_with(me, sysinfo::System::new, || open(true)),
            Presence::Gone
        );
        assert_eq!(
            presence_with(me, sysinfo::System::new, || Object::Refused),
            Presence::Running
        );
    }

    /// sysinfo can drop a live process (macOS): a pid it does not list that still answers is Gone only when its own state is
    /// a zombie, never because it answered.
    #[test]
    fn a_live_process_that_sysinfo_does_not_list_is_not_gone() {
        assert_eq!(
            classify(None, || Exists::Yes, || Some(false)),
            Presence::Unknown,
            "answers, not a zombie"
        );
        assert_eq!(
            classify(None, || Exists::Yes, || None),
            Presence::Unknown,
            "answers, and its state cannot be read"
        );
        assert_eq!(
            classify(None, || Exists::Yes, || Some(true)),
            Presence::Gone,
            "answers, a zombie"
        );
    }

    #[test]
    fn the_state_of_a_zombie_is_read_from_the_os_records() {
        // Linux /proc/<pid>/stat: the command may hold spaces and parentheses; the state follows the last ')'.
        let line = |name: &str, state: &str, threads: &str| {
            format!("12 ({name}) {state} 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 {threads} 0 99 0 0")
        };
        for (name, state, threads, ended) in [
            ("a (b) c", "Z", "1", Some(true)),
            ("x", "X", "0", Some(true)),
            ("x", "x", "0", Some(true)),
            // Its first thread has ended, and others run on.
            ("x", "Z", "2", Some(false)),
            ("x", "Z", "many", None),
            ("a) Z", "S", "1", Some(false)),
            ("x", "S", "1", Some(false)),
        ] {
            let line = line(name, state, threads);
            assert_eq!(sys::ended_in_stat(&line), ended, "{line}");
        }
        assert_eq!(sys::ended_in_stat("12 (x) Z 1 2 3"), None, "cut short");
        // Cut in the middle of its 12 threads: the 1 that is left is not their number.
        let whole = line("x", "Z", "12");
        let cut = &whole[..whole.find("12 0 99").unwrap() + 1];
        assert!(cut.ends_with(" 20 0 1"), "{cut}");
        assert_eq!(sys::ended_in_stat(cut), None, "{cut}");
        assert_eq!(sys::ended_in_stat(&whole), Some(false));
        assert_eq!(sys::ended_in_stat("garbage"), None);
        // macOS kinfo_proc: p_stat is byte 36, SZOMB is 5.
        let mut buf = [0u64; 128];
        assert_eq!(sys::zombie_from_kinfo(0, 648, &buf), Some(false));
        buf[4] = u64::from_ne_bytes([0, 0, 0, 0, 5, 0, 0, 0]); // byte 36 of the buffer
        assert_eq!(sys::zombie_from_kinfo(0, 648, &buf), Some(true), "SZOMB");
        assert_eq!(
            sys::zombie_from_kinfo(1, 648, &buf),
            None,
            "a failed sysctl says nothing"
        );
        assert_eq!(
            sys::zombie_from_kinfo(0, 36, &buf),
            None,
            "too short to hold p_stat"
        );
    }

    fn exiting_child() -> Child {
        #[cfg(unix)]
        let mut c = crate::command("true");
        #[cfg(windows)]
        let mut c = {
            let mut c = crate::command("cmd");
            c.args(["/C", "exit", "0"]);
            c
        };
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c.spawn().expect("a child that exits at once")
    }

    /// Blocks until the child has exited without reaping it (Unix: [`crate::sys::peek_child`], so it stays a zombie; Windows: the
    /// process object lives on while the `Child` holds its handle).
    fn wait_exited_keeping_it(child: &mut Child) {
        #[cfg(unix)]
        paddock_testkit::wait::wait_for("the child's end", || {
            crate::sys::peek_child(child.id()).unwrap()
        });
        #[cfg(windows)]
        {
            child.wait().expect("the child exits");
        }
    }

    /// An exited child whose handle (Windows) or zombie entry (Unix) is still there is gone: it runs nothing.
    #[test]
    fn an_exited_child_that_is_not_yet_reaped_is_gone() {
        let mut child = exiting_child();
        let pid = child.id();
        wait_exited_keeping_it(&mut child);
        assert_eq!(presence(pid), Presence::Gone);
        // The same look through the primitives alone: sysinfo hiding it must not change the answer.
        assert_eq!(
            classify(None, || sys::pid_exists(pid), || sys::is_ended(pid)),
            Presence::Gone
        );
        child.wait().expect("reaped");
    }

    /// Every look at a child that has just been collected says it ended, at once, in every one of many repeats: the process
    /// table, the exit code and the process object (CI run 11747: the table of a Windows runner still listed such a child). Prints
    /// the tally of what each look said side by side, so a run shows which of them lags.
    #[test]
    fn every_look_at_a_just_collected_child_says_it_ended() {
        use std::collections::BTreeMap;
        const REPEATS: usize = 300;
        let mut tally: BTreeMap<String, usize> = BTreeMap::new();
        let mut late = 0usize;
        for _ in 0..REPEATS {
            let mut child = exiting_child();
            let pid = child.id();
            wait_exited_keeping_it(&mut child);
            let table = table_look(pid, sysinfo::System::new);
            let exists = sys::pid_exists(pid);
            let object = sys::object(pid);
            // conformance: pid-liveness — the pid is this test's own unreaped child, whose handle holds the pid
            let settled = presence(pid);
            if settled != Presence::Gone {
                late += 1;
            }
            *tally
                .entry(format!(
                    "table={table:?} exists={exists:?} object_signalled={} presence={settled:?}",
                    object.is_signalled()
                ))
                .or_default() += 1;
            child.wait().expect("reaped");
        }
        eprintln!("looks at {REPEATS} collected children: {tally:#?}");
        assert_eq!(
            late, 0,
            "a look said the collected child still runs: {tally:#?}"
        );
    }

    /// After the child is reaped, the OS says no such process (ESRCH; Windows: invalid parameter).
    #[cfg(unix)]
    #[test]
    fn a_reaped_child_is_gone_by_no_such_process() {
        let mut child = exiting_child();
        let pid = child.id();
        child.wait().expect("reaped");
        assert_eq!(sys::pid_exists(pid), Exists::No);
        assert_eq!(presence(pid), Presence::Gone);
    }

    /// A live child is running, and a seam that hides it from sysinfo does not make it gone.
    #[cfg(unix)]
    #[test]
    fn a_live_child_hidden_from_sysinfo_is_not_gone() {
        let mut child = crate::command("sleep").arg("30").spawn().expect("sleep");
        let pid = child.id();
        assert_eq!(presence(pid), Presence::Running);
        assert_ne!(
            classify(None, || sys::pid_exists(pid), || sys::is_ended(pid)),
            Presence::Gone,
            "listed by the OS, not a zombie"
        );
        child.kill().expect("kill");
        child.wait().expect("reaped");
    }

    /// Positive control: a process this user may not signal (pid 1, root's) is never reported gone, and on macOS, where sysinfo
    /// lists it with start time 0 and status Unknown, it is not reported running either: nothing is known of it.
    #[cfg(unix)]
    #[test]
    fn a_process_of_another_user_is_not_gone() {
        // SAFETY: geteuid has no arguments and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let seen = presence(1);
        assert_ne!(seen, Presence::Gone, "pid 1 runs");
        #[cfg(target_os = "macos")]
        assert_eq!(
            seen,
            Presence::Unknown,
            "start time 0 and status Unknown: not known"
        );
    }

    /// Positive control (Windows): the System process (pid 4) runs and may not be opened; it is never reported gone.
    #[cfg(windows)]
    #[test]
    fn the_system_process_is_never_gone() {
        assert_ne!(presence(4), Presence::Gone);
        assert_ne!(sys::pid_exists(4), Exists::No);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::Supervised;
    use crate::sys;

    /// A shell that leads a group of its own, starts a helper in it that lives 50 s at most, says its number and runs `then`.
    fn leader_and_helper(then: &str) -> (std::process::Child, ProcessId, ProcessId) {
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        let spawned = crate::recorded::Stamp::now();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test holds and ends the child"
        )]
        let mut shell = crate::command("sh")
            .args(["-c", &format!("sleep 50 & echo $!; {then}")])
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // Not collected before the test does it, so the number is its own all the time.
        let leader = ProcessId::of(shell.id()).unwrap();
        let mut line = String::new();
        std::io::BufReader::new(shell.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let helper = crate::recorded::printed(line.trim().parse().unwrap(), spawned)
            .expect_running("the helper");
        assert_eq!(sys::group_of(helper.pid()), Some(leader.pid()));
        (shell, leader, helper)
    }

    /// Somebody has the number of the group, and who it is cannot be read. It can be a stranger who leads a group of his own by now, so
    /// nobody there gets a signal, and it is said (rule 53).
    #[test]
    fn a_group_whose_number_somebody_unknown_holds_gets_no_signal() {
        let (mut shell, leader, helper) = leader_and_helper("wait");
        let end = end_group_read(leader.pid(), Some(leader), |_| None);
        assert!(end.unread.is_some(), "nobody there got a signal: {end:?}");
        let left = end.left;
        let live = !leader.has_ended() && !helper.has_ended();
        assert_eq!(kill_tree(leader).left(), Leftover::Nobody);
        shell.wait().unwrap();
        assert!(live, "somebody got a signal");
        let Leftover::NotKnown(why) = left else {
            panic!("{left:?}")
        };
        assert!(why.contains(&format!("pid {}", leader.pid())), "{why}");
        // Nobody has the number any more: it is still the group's as long as a member lives, so that one is ended.
        let (mut shell, leader, helper) = leader_and_helper("exit 0");
        shell.wait().unwrap();
        assert!(!helper.has_ended());
        assert_eq!(kill_tree(leader).left(), Leftover::Nobody);
        assert!(helper.has_ended());
    }

    /// A leader that has ended and waits to be collected still says when it started, so its number is known to be its own.
    #[test]
    fn the_group_of_a_leader_that_ended_and_is_not_collected_is_ended() {
        let (mut shell, leader, helper) = leader_and_helper("exit 0");
        paddock_testkit::wait::wait_until("the leader has ended", || leader.has_ended());
        assert_eq!(ProcessId::of(leader.pid()), Some(leader));
        assert!(!helper.has_ended());
        assert_eq!(kill_tree(leader).left(), Leftover::Nobody);
        assert!(helper.has_ended());
        shell.wait().unwrap();
    }

    #[test]
    fn an_unreadable_process_table_is_not_a_process_that_was_gone() {
        let id = ProcessId::new(4242, StartTime::from_micros(1));
        assert_eq!(
            terminate_by(id, Duration::ZERO, &|_| Presence::Unknown, &|_| false),
            Terminated::Unknown
        );
        assert_eq!(
            terminate_by(id, Duration::ZERO, &|_| Presence::Gone, &|_| false),
            Terminated::Gone
        );
    }

    #[test]
    fn a_table_that_becomes_unreadable_during_the_grace_period_is_not_a_graceful_stop() {
        let id = ProcessId::new(4242, StartTime::from_micros(1));
        let looks = std::cell::Cell::new(0);
        let look = |_: ProcessId| {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                Presence::Running
            } else {
                Presence::Unknown
            }
        };
        assert_eq!(
            terminate_by(id, Duration::from_millis(200), &look, &|_| true),
            Terminated::Unknown
        );
    }

    /// A dying process is for a moment listed nowhere yet still answers: one unknown look inside the grace is not the answer.
    #[test]
    fn an_unknown_look_that_clears_inside_the_grace_period_is_still_a_graceful_stop() {
        let id = ProcessId::new(4242, StartTime::from_micros(1));
        let looks = std::cell::Cell::new(0);
        let look = |_: ProcessId| {
            looks.set(looks.get() + 1);
            match looks.get() {
                1 => Presence::Running,
                2 => Presence::Unknown,
                _ => Presence::Gone,
            }
        };
        assert_eq!(
            terminate_by(id, Duration::from_secs(5), &look, &|_| true),
            Terminated::Gracefully
        );
    }

    /// A polite request that outlasts the grace period (the closure stands in for a slow `ask`, so the loop never looks): the
    /// process is judged by a look taken after it, and is never ended on an assumed Running.
    #[test]
    fn a_request_that_outlasts_the_grace_period_is_followed_by_a_real_look_before_any_kill() {
        let id = ProcessId::new(4242, StartTime::from_micros(1));
        let after = |second: Presence| {
            let looks = std::cell::Cell::new(0);
            let look = move |_: ProcessId| {
                looks.set(looks.get() + 1);
                if looks.get() == 1 {
                    Presence::Running
                } else {
                    second
                }
            };
            terminate_by(id, Duration::ZERO, &look, &|_| true)
        };
        assert_eq!(
            after(Presence::Unknown),
            Terminated::Unknown,
            "not known: nothing is ended"
        );
        assert_eq!(
            after(Presence::Gone),
            Terminated::Gracefully,
            "it stopped while the request was made"
        );
    }

    #[test]
    fn a_process_seen_gone_during_the_grace_period_stopped_gracefully() {
        let id = ProcessId::new(4242, StartTime::from_micros(1));
        let looks = std::cell::Cell::new(0);
        let look = |_: ProcessId| {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                Presence::Running
            } else {
                Presence::Gone
            }
        };
        assert_eq!(
            terminate_by(id, Duration::from_secs(5), &look, &|_| true),
            Terminated::Gracefully
        );
    }

    /// Only `taskkill`'s own exit code says that a program was not asked. After one that we ended it may have been, so it gets its grace.
    #[test]
    fn a_program_that_may_have_been_asked_to_close_gets_its_grace() {
        use crate::Outcome;
        let id = ProcessId::new(4242, StartTime::from_micros(1));
        for (taskkill, asked) in [
            (Outcome::fake_exit(0), true),
            (Outcome::fake_exit(128), false),
            (Outcome::TimedOut, true),
            (Outcome::OutputCap, true),
        ] {
            assert_eq!(
                crate::sys::may_have_been_asked(&taskkill),
                asked,
                "{taskkill:?}"
            );
        }
        let looks = std::cell::Cell::new(0);
        let look = |_: ProcessId| {
            looks.set(looks.get() + 1);
            if looks.get() == 1 {
                Presence::Running
            } else {
                Presence::Gone
            }
        };
        let ask = |_: ProcessId| crate::sys::may_have_been_asked(&Outcome::TimedOut);
        assert_eq!(
            terminate_by(id, Duration::from_secs(5), &look, &ask),
            Terminated::Gracefully
        );
    }

    fn broken() -> Result<sysinfo::System, sysinfo::Error> {
        Err(sysinfo::Error::Unsupported)
    }

    #[test]
    fn an_unreadable_process_table_is_unknown_and_unknown_is_not_gone() {
        let me = std::process::id();
        assert_eq!(
            presence_with(me, broken, || sys::object(me)),
            Presence::Unknown
        );
        assert_eq!(
            presence_with(me, sysinfo::System::new, || sys::object(me)),
            Presence::Running
        );
        assert_eq!(
            presence_with(u32::MAX - 1, sysinfo::System::new, || sys::object(
                u32::MAX - 1
            )),
            Presence::Gone
        );
        assert!(
            Presence::Unknown.may_be_alive(),
            "unknown counts as alive for a sweep"
        );
        assert!(Presence::Running.may_be_alive());
        assert!(!Presence::Gone.may_be_alive());
        // conformance: pid-liveness — a test of the raw-pid answer itself or of a child this test owns
        assert!(presence(me).may_be_alive());
        // conformance: pid-liveness — a test of the raw-pid answer itself or of a child this test owns
        assert!(!presence(u32::MAX - 1).may_be_alive());
        assert_eq!(processes_mentioning_with("anything", broken), None);
    }

    use crate::testchild::{Mode, child, lines};
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;

    fn ready(s: &mut Supervised) {
        let out = s.take_stdout().unwrap();
        let mut r = BufReader::new(out);
        let mut l = String::new();
        loop {
            l.clear();
            assert!(
                r.read_line(&mut l).unwrap() > 0,
                "child ended before it was ready"
            );
            if lines(&l) == ["ready"] {
                return;
            }
        }
    }

    #[test]
    fn a_dead_pid_is_gone() {
        let mut c = child(Mode::Exit3);
        c.stdout(Stdio::null());
        let mut ch = c.spawn().unwrap();
        let id = ProcessId::of(ch.id()).expect("an unreaped child has an identity");
        ch.wait().unwrap();
        // conformance: pid-liveness — a test of the raw-pid answer itself or of a child this test owns
        assert!(presence(id.pid()) == Presence::Gone && id.has_ended());
        assert_eq!(terminate(id, Duration::from_secs(1)), Terminated::Gone);
        assert_eq!(end(id), Ending::Gone); // harmless
        assert!(!ask(id));
    }

    /// The checked ask (macOS, and Linux without pidfds) delivers SIGTERM to the process it names, and the plain kill ends it.
    #[cfg(unix)]
    #[test]
    fn the_checked_ask_and_the_plain_kill_reach_the_process_they_name() {
        let mut c = child(Mode::Polite);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        ready(&mut s);
        let id = s.process().unwrap();
        assert_eq!(ask_checked(id), (Holder::Same, true));
        let gone = crate::statewait::wait_state(id, paddock_testkit::wait::HANG_GUARD, |s| {
            s != crate::RunState::Running
        });
        assert!(gone, "a polite process stops when asked");
        // A pid that was handed on is not signalled, and a process that is gone cannot be killed.
        let other = ProcessId::new(id.pid(), crate::StartTime::from_micros(1));
        assert!(!ask_checked(other).1);
        let mut c = child(Mode::Polite);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        ready(&mut s);
        let victim = s.process().unwrap();
        assert!(RealOs.kill_pid(victim.pid()));
        assert!(!RealOs.kill_pid(0));
    }

    #[test]
    fn a_polite_process_stops_within_the_grace_period() {
        let mut c = child(Mode::Polite);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        ready(&mut s);
        let id = s.process().unwrap();
        // Reap concurrently: a child of ours stays a zombie until waited for, which `is_alive` does not count.
        assert_eq!(
            terminate(id, Duration::from_secs(60)),
            Terminated::Gracefully
        );
        // conformance: pid-liveness — a test of the raw-pid answer itself or of a child this test owns
        assert_eq!(presence(id.pid()), Presence::Gone);
    }

    #[test]
    fn a_process_that_ignores_the_request_is_killed_after_the_grace_period() {
        let mut c = child(Mode::IgnoreTerm);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        ready(&mut s);
        let id = s.process().unwrap();
        assert_eq!(terminate(id, Duration::ZERO), Terminated::Killed);
        let mut rest = String::new();
        let _ = s.take_stdout().map(|mut o| o.read_to_string(&mut rest));
    }

    #[test]
    fn kill_tree_ends_a_child_and_its_grandchild() {
        let mut c = child(Mode::Tree);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let mut grand = None;
        let mut l = String::new();
        while grand.is_none() {
            l.clear();
            assert!(r.read_line(&mut l).unwrap() > 0);
            grand = crate::testchild::told_in(&l);
        }
        let grand = grand.unwrap();
        assert!(grand.confirmed_running() && s.process().unwrap().confirmed_running());
        kill_tree(s.process().unwrap());
        // Both ends of the shared stdout pipe are closed only when the whole tree is dead.
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert!(crate::testchild::is_gone(grand), "the grandchild survived");
        assert!(s.wait().is_some());
    }

    #[test]
    fn processes_are_found_by_their_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut c = child(Mode::Polite);
        c.arg(&marker).stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        ready(&mut s);
        let found = processes_mentioning(&marker).unwrap();
        assert!(found.contains(&s.process().unwrap()), "{found:?}");
        drop(s.kill());
        assert!(
            processes_mentioning(&marker)
                .unwrap()
                .iter()
                .all(|p| p.has_ended())
        );
    }

    #[test]
    fn descendants_are_found_by_walking_the_process_table() {
        let mut c = child(Mode::Tree);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        let mut r = BufReader::new(s.take_stdout().unwrap());
        let mut grand = None;
        let mut l = String::new();
        while grand.is_none() {
            l.clear();
            assert!(r.read_line(&mut l).unwrap() > 0);
            grand = crate::testchild::told_in(&l);
        }
        let root = s.process().unwrap();
        let grand = grand.unwrap();
        assert!(descendants_of(root).unwrap().contains(&grand));
        assert_eq!(
            descendants_of(ProcessId::new(u32::MAX - 1, StartTime::from_micros(1))),
            Some(vec![])
        );
        let stale = ProcessId::new(
            grand.pid(),
            StartTime::from_micros(grand.started().as_micros() + 1),
        );
        assert_eq!(
            end(stale),
            Ending::NotOurs(grand.started()),
            "another start time is another process"
        );
        assert!(!ask(stale));
        assert!(grand.confirmed_running(), "the grandchild was left alone");
        drop(s.kill());
    }

    #[test]
    fn a_process_that_ignores_the_request_is_waited_for_until_the_grace_period_ends() {
        let mut c = child(Mode::IgnoreTerm);
        c.stdout(Stdio::piped());
        let mut s = Supervised::spawn(c).unwrap();
        ready(&mut s);
        // It cannot stop gracefully, so the outcome does not depend on how long the wait takes.
        assert_eq!(
            terminate(s.process().unwrap(), Duration::from_millis(60)),
            Terminated::Killed
        );
        drop(s.kill());
    }

    /// `kill(-group, 0)` counts a zombie as a member; the guardian waits for a group to empty, so a group whose members
    /// only wait to be reaped (a container whose init does not reap) must read as empty, and one with a running member not.
    #[cfg(unix)]
    #[test]
    fn a_group_of_zombies_has_no_member_that_runs() {
        use std::os::unix::process::CommandExt;
        let mut dead = crate::command("/bin/sh");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test holds and ends the child"
        )]
        dead.args(["-c", "exit 0"]).process_group(0);
        let mut dead = dead.spawn().unwrap();
        let zombie = dead.id();
        // Not waited for: it stays a zombie until this test reaps it.
        paddock_testkit::wait::wait_until("the child to exit and wait to be reaped", || {
            crate::sys::is_ended(zombie) == Some(true)
        });
        // Linux counts the zombie; macOS does not (killpg fails there), so the check below holds either way.
        #[cfg(target_os = "linux")]
        assert!(
            crate::sys::signal_group(zombie, 0),
            "the OS still counts the zombie as a member of its group"
        );
        assert!(!group_exists(zombie), "a zombie is not a member that runs");
        dead.wait().unwrap();

        let mut live = crate::command("/bin/sh");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test holds and ends the child"
        )]
        live.args(["-c", "exec sleep 60"]).process_group(0);
        let mut live = live.spawn().unwrap();
        assert!(group_exists(live.id()));
        live.kill().unwrap();
        // Between the kill and the reap the child is a zombie: not a running member either.
        paddock_testkit::wait::wait_until("the killed group to have no running member", || {
            !group_exists(live.id())
        });
        live.wait().unwrap();
    }

    /// stat lines as Linux writes them: pid (name) state ppid pgrp session tty tpgid flags minflt cminflt majflt cmajflt utime
    /// stime cutime cstime priority nice num_threads ...
    fn stat(name: &str, state: &str, pgrp: u32, threads: u32) -> String {
        format!("42 ({name}) {state} 1 {pgrp} 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 {threads} 0 5 0 0")
    }

    #[test]
    fn a_stat_line_gives_its_group_and_whether_it_runs() {
        assert_eq!(
            parse_group_and_running(stat("sh", "S", 7, 1).as_bytes()),
            Some((Some(7), true))
        );
        assert_eq!(
            parse_group_and_running(stat("sh", "Z", 7, 1).as_bytes()),
            Some((Some(7), false))
        );
        assert_eq!(
            parse_group_and_running(stat("sh", "X", 7, 1).as_bytes()),
            Some((Some(7), false))
        );
        // A zombie leader whose other threads still run is running.
        assert_eq!(
            parse_group_and_running(stat("sh", "Z", 7, 3).as_bytes()),
            Some((Some(7), true))
        );
        // A name with spaces and parentheses does not shift the fields.
        assert_eq!(
            parse_group_and_running(stat("a) S (b c", "S", 9, 1).as_bytes()),
            Some((Some(9), true))
        );
        assert_eq!(parse_group_and_running(b"42 (sh) S 1"), None);
        assert_eq!(parse_group_and_running(b"garbage"), None);
    }

    /// A process the kernel is releasing (state X or Z, its signal handlers already detached) writes its group and session as
    /// -1, its parent as 0 and no threads (`do_task_stat` in fs/proc/array.c keeps the defaults when it cannot lock them). Such a
    /// process is in no group and runs nothing; it is not a stat of unknown meaning. Run 8366 failed
    /// `a_group_of_zombies_has_no_member_that_runs` because an unrelated process ended while `/proc` was read: this line, seen
    /// in the CI image, made the zombie's group read as running.
    #[test]
    fn a_process_being_released_is_in_no_group_and_does_not_make_one_run() {
        let released = b"12501 (true) X 0 -1 -1 0 -1 4227084 130 0 0 0 0 0 0 0 20 0 0 0 50025098 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 17 2 0 0 0 0 0 0 0 0 0 0 0 0 0\n";
        assert_eq!(parse_group_and_running(released), Some((None, false)));
        let released_zombie = b"12838 (true) Z 0 -1 -1 0 -1 4227084 130 0 0 0 0 0 0 0 20 0 0 0 50025100 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 17 3 0 0 0 0 0 0 0 0 0 0 0 0 0\n";
        assert_eq!(
            parse_group_and_running(released_zombie),
            Some((None, false))
        );
        // A negative group on a process that is not dead is not a released process: unknown, so it counts as running.
        assert_eq!(
            parse_group_and_running(b"42 (sh) S 0 -1 -1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0"),
            None
        );

        let root = tempfile::tempdir().unwrap();
        let put = |pid: &str, text: &[u8]| {
            let d = root.path().join(pid);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("stat"), text).unwrap();
        };
        put("10", stat("sh", "Z", 7, 1).as_bytes());
        put("12501", released);
        assert_eq!(
            group_runs_in_proc(root.path(), 7),
            Some(false),
            "a zombie is not a member that runs, and a process being released is in no group"
        );
    }

    #[test]
    fn a_group_runs_while_a_member_that_is_not_a_zombie_is_in_it() {
        let root = tempfile::tempdir().unwrap();
        let put = |pid: &str, text: String| {
            let d = root.path().join(pid);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("stat"), text).unwrap();
        };
        put("10", stat("a", "Z", 7, 1));
        put("11", stat("b", "S", 7, 1));
        put("12", stat("c", "S", 99, 1));
        std::fs::create_dir_all(root.path().join("self")).unwrap(); // not a pid
        std::fs::create_dir_all(root.path().join("13")).unwrap(); // ended: no stat
        assert_eq!(group_runs_in_proc(root.path(), 7), Some(true));
        put("11", stat("b", "Z", 7, 1));
        assert_eq!(
            group_runs_in_proc(root.path(), 7),
            Some(false),
            "only zombies, and another group's process"
        );
        assert_eq!(group_runs_in_proc(root.path(), 5), Some(false));
        assert_eq!(group_runs_in_proc(&root.path().join("missing"), 7), None);
    }

    /// The listing breaks off, and every process seen until then is another group's or none that runs.
    #[test]
    fn a_listing_that_breaks_off_does_not_say_that_a_group_is_empty() {
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("10");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("stat"), stat("a", "S", 99, 1)).unwrap();
        let all = || std::fs::read_dir(root.path()).unwrap();
        assert_eq!(group_runs_among(all(), 7).unwrap(), Some(false));
        let broken = all().chain([Err(std::io::Error::other("the disk"))]);
        assert!(group_runs_among(broken, 7).is_err());
    }

    /// A name that is not UTF-8 is still a process that runs (unknown is never read as gone, ADR 0081); an empty /proc, or a
    /// stat that cannot be parsed, is not a reason to call a group empty either.
    #[test]
    fn a_stat_that_is_not_text_or_a_proc_without_pids_is_not_read_as_gone() {
        let root = tempfile::tempdir().unwrap();
        let d = root.path().join("11");
        std::fs::create_dir_all(&d).unwrap();
        let mut bytes = b"11 (a\xff) b) S 1 7 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0".to_vec();
        bytes.extend_from_slice(b"\n");
        std::fs::write(d.join("stat"), &bytes).unwrap();
        assert_eq!(group_runs_in_proc(root.path(), 7), Some(true));
        assert_eq!(group_runs_in_proc(root.path(), 5), Some(false));
        // A stat that exists but cannot be parsed: running, as far as is known.
        std::fs::write(d.join("stat"), b"\xff\xfe").unwrap();
        assert_eq!(group_runs_in_proc(root.path(), 7), Some(true));
        // No pid entry at all: nothing is known.
        let empty = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(empty.path().join("self")).unwrap();
        assert_eq!(group_runs_in_proc(empty.path(), 7), None);
    }

    #[test]
    fn a_table_that_cannot_be_read_is_not_known_and_this_process_is_listed_with_its_identity() {
        let broken = || Err(sysinfo::Error::Unsupported);
        assert_eq!(processes_with_command_lines_with(broken), None);
        assert_eq!(processes_inside_with(&[], broken), None);
        let own = std::process::id();
        let me = ProcessId::of(own).unwrap();
        let listed = processes_with_command_lines().unwrap();
        assert!(
            listed
                .iter()
                .any(|(id, line)| *id == me && !line.is_empty()),
            "this test process is in the list with the identity ProcessId::of gives"
        );
    }
}

#[cfg(test)]
mod guard_tests {
    /// Every door through which a program is ended or asked to end asks the guard for tests before it acts.
    #[test]
    fn what_ends_a_program_asks_the_guard_first() {
        let source = include_str!("tree.rs");
        for signature in [
            "pub fn kill_tree(",
            "pub fn ask_outcome(",
            "pub fn pass_on(",
            "pub fn end(",
        ] {
            assert!(
                paddock_testkit::only_on_ci::asks_first(source, signature, "before_ending(", 1),
                "{signature}"
            );
        }
        let question = "test_guard::before_ending(&id, since)";
        assert!(paddock_testkit::only_on_ci::asks_first(
            source,
            "fn before_ending(",
            question,
            3
        ));
        for removal in [
            "paddock_env::remove_tree(path)",
            "paddock_env::remove_file(path)",
        ] {
            assert!(
                paddock_testkit::only_on_ci::asks_first(
                    crate::cleanup::SOURCE,
                    "fn try_remove(",
                    removal,
                    4
                ),
                "{removal}"
            );
        }
    }
}
