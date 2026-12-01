//! Which ETW sessions belong to a Debrief that is gone: the decision, apart from the OS, so every platform tests it.

/// What a look at the process that owns a session found (rule 53: "could not look" is not "gone").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// The process runs.
    Running,
    /// The OS said no process has the pid.
    Gone,
    /// The look was refused or failed (an elevated Debrief, or one of another user, refuses `OpenProcess`): nothing is known.
    Unknown,
}

/// `ERROR_INVALID_PARAMETER`: what `OpenProcess` says for a pid nobody holds.
pub const ERROR_INVALID_PARAMETER: u32 = 87;

/// What a failed `OpenProcess` (Win32 error `code`) means: only "invalid parameter" says no such process; access denied
/// and everything else leave the owner unknown.
pub fn owner_after_open_failed(code: u32) -> Owner {
    if code == ERROR_INVALID_PARAMETER {
        Owner::Gone
    } else {
        Owner::Unknown
    }
}

/// The name of a session: `<prefix><pid>[-s<start>]-<target>-<n>`. `start` is its owner's start in microseconds when the owner's
/// start could be read; with it a reused pid is told from the owner (ADR NEW-owned-records P9, P11: A9).
pub fn session_name_for(prefix: &str, pid: u32, start_us: Option<u64>, target: u32, n: u64) -> String {
    match start_us {
        Some(us) => format!("{prefix}{pid}-s{us}-{target}-{n}"),
        None => format!("{prefix}{pid}-{target}-{n}"),
    }
}

/// The owner a session name records: its pid and, when the name carries one, its start in microseconds. The `-s` part cannot be
/// a target (targets are numbers), so a name from before it was written reads as no start.
fn name_owner(rest: &str) -> Option<(u32, Option<u64>)> {
    let mut parts = rest.split('-');
    let pid = parts.next()?.parse::<u32>().ok()?;
    let start = parts.next().and_then(|p| p.strip_prefix('s')).and_then(|d| d.parse::<u64>().ok());
    Some((pid, start))
}

/// Whether a session name with `prefix` belongs to a Debrief that is no longer running. Only an owner seen gone counts: an
/// owner that cannot be looked at keeps its session. A pid that runs still keeps it, except when the name carries the owner's
/// start and `started` (the start of the process that holds the pid now, in microseconds) reads another one: the pid was reused.
/// A start that cannot be read keeps the session. Names without a start are judged by the pid alone.
pub fn is_orphan(prefix: &str, name: &str, owner: impl Fn(u32) -> Owner, started: impl Fn(u32) -> Option<u64>) -> bool {
    let Some((pid, named)) = name.strip_prefix(prefix).and_then(name_owner) else {
        return false;
    };
    if pid == std::process::id() {
        return false;
    }
    match owner(pid) {
        Owner::Gone => true,
        Owner::Running => matches!((named, started(pid)), (Some(was), Some(now)) if was != now),
        Owner::Unknown => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFIX: &str = "Debrief-dotnet-";

    #[test]
    fn only_a_session_whose_owner_is_seen_gone_is_an_orphan() {
        let name = "Debrief-dotnet-999999-5-1";
        assert!(is_orphan(PREFIX, name, |_| Owner::Gone, |_| None));
        assert!(!is_orphan(PREFIX, name, |_| Owner::Running, |_| None));
        assert!(
            !is_orphan(PREFIX, name, |_| Owner::Unknown, |_| None),
            "an owner that refuses the look (elevated Debrief) keeps its session"
        );
    }

    #[test]
    fn our_own_and_foreign_sessions_are_never_orphans() {
        let me = std::process::id();
        assert!(!is_orphan(PREFIX, &format!("Debrief-dotnet-{me}-5-1"), |_| Owner::Gone, |_| None));
        assert!(!is_orphan(PREFIX, "Debrief-native-999999-5-1", |_| Owner::Gone, |_| None));
        assert!(!is_orphan(PREFIX, "Debrief-dotnet-notapid-5-1", |_| Owner::Gone, |_| None));
    }

    #[test]
    fn access_denied_is_unknown_and_only_invalid_parameter_is_gone() {
        assert_eq!(owner_after_open_failed(ERROR_INVALID_PARAMETER), Owner::Gone);
        assert_eq!(owner_after_open_failed(5), Owner::Unknown, "ERROR_ACCESS_DENIED");
        assert_eq!(owner_after_open_failed(1), Owner::Unknown);
    }

    /// ADR NEW-owned-records P11, A9: a session name that carries its owner's start (`-s<microseconds>`) belongs to a process
    /// that is gone when a process now holding the pid started at another time: the pid was reused.
    #[test]
    fn a_reused_pid_does_not_keep_an_etw_session() {
        let name = "Debrief-dotnet-4242-s1700000000000000-5-1";
        assert!(
            is_orphan(PREFIX, name, |_| Owner::Running, |_| Some(1_700_000_000_000_001)),
            "one microsecond later is another process"
        );
        assert!(
            !is_orphan(PREFIX, name, |_| Owner::Running, |_| Some(1_700_000_000_000_000)),
            "the same start keeps the session"
        );
        assert!(
            !is_orphan(PREFIX, name, |_| Owner::Running, |_| None),
            "a start that cannot be read keeps the session"
        );
        assert!(
            !is_orphan(PREFIX, name, |_| Owner::Unknown, |_| Some(1)),
            "an unknown owner keeps it"
        );
        assert!(
            is_orphan(PREFIX, name, |_| Owner::Gone, |_| None),
            "a gone owner loses it, as before"
        );
    }

    #[test]
    fn a_name_round_trips_through_its_owner_and_start() {
        let named = session_name_for(PREFIX, 4242, Some(1_700_000_000_000_000), 7, 3);
        assert_eq!(named, "Debrief-dotnet-4242-s1700000000000000-7-3");
        assert_eq!(
            name_owner(named.strip_prefix(PREFIX).unwrap()),
            Some((4242, Some(1_700_000_000_000_000)))
        );
        let old = session_name_for(PREFIX, 4242, None, 7, 3);
        assert_eq!(old, "Debrief-dotnet-4242-7-3");
        assert_eq!(name_owner(old.strip_prefix(PREFIX).unwrap()), Some((4242, None)));
        assert_eq!(name_owner("x-s1-1-1"), None, "not a pid");
    }

    /// A name from before the start was written (or from another Debrief version) is judged by its pid alone.
    #[test]
    fn an_old_name_is_kept_while_its_pid_lives() {
        let old = "Debrief-dotnet-4242-5-1";
        assert!(!is_orphan(PREFIX, old, |_| Owner::Running, |_| Some(7)));
        assert!(is_orphan(PREFIX, old, |_| Owner::Gone, |_| Some(7)));
    }
}
