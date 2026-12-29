//! The session of Claude Code around this process: who it is, whether it may be watched and woken, and whether it is still there.

use super::claude::Window;
use crate::ci_tool::ToolCall;
use crate::git::Git;
use crate::worktree::git::canonical;
use devkit_next::{Fact, Process};
use paddock_proc::{Presence, ProcessId, identity, parent_of, snapshot};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

/// Claude Code names its process, its program and the conversation to everything it starts.
const PID: &str = "CLAUDE_PID";
const PROGRAM: &str = "CLAUDE_CODE_EXECPATH";
const NUMBER: &str = "CLAUDE_CODE_SESSION_ID";

/// The line that a hook of Claude Code runs, for all three events. Code 2 wakes the session, and `./dev` itself ends with 2 after a mistake or
/// writes about a build, so the line wakes only with our own code and our own first words, and hands on nothing else. The time is taken before
/// anything can wait. The shell also names itself, on Windows by the number that the system knows: only it can tell the session.
///
/// The session may have gone to another folder, one that is gone since or another repository, and `./dev` belongs to the folder it runs in. So
/// the line goes to the project first, and there to the top of the checkout: a session may have begun in a folder below it. When it can't, it
/// ends with 1, which stops no turn, and the reason stands where `./dev next` finds it.
///
/// All hooks of this person share the file of the errors, and a watcher writes there for hours. So the line empties it, and everybody writes at
/// its end. It is emptied by `true` and not by `:`, with which some shells end with 2 when the file can't be opened.
pub const LINE: &str = concat!(
    "at=$(date +%s); s=$(cat /proc/$$/winpid 2>/dev/null || echo $$); d=\"${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}\"; mkdir -p \"$d\"; e=\"$d/next-hook.err\"; true >\"$e\"; ",
    "p=\"$CLAUDE_PROJECT_DIR\"; ",
    "{ [ -n \"$p\" ] && cd \"$p/\" 2>>\"$e\" && t=$(git rev-parse --show-toplevel 2>>\"$e\") && cd \"$t\" 2>>\"$e\"; } || ",
    "{ echo \"no project is at CLAUDE_PROJECT_DIR, which is '$p'\" >>\"$e\"; exit 1; }; ",
    "t=$(./dev next hook --at \"$at\" --shell \"$s\" 2>>\"$e\"); ",
    "case \"$?:$t\" in \"93:From the devkit: \"*) printf '%s\\n' \"$t\" >&2; exit 2;; 0:*) exit 0;; *) exit 1;; esac",
);

/// The session that started this process.
#[derive(Debug, Clone)]
pub struct Own {
    /// Its process.
    pub process: Process,
    /// The number of its conversation; `None`: it gave none.
    pub number: Option<String>,
    /// The program that lists the sessions.
    program: String,
}

impl Own {
    /// Reads it from the environment; `None`: no session started this process.
    ///
    /// # Errors
    /// The process it names can't be looked at.
    pub fn of(env: &HashMap<String, String>) -> Result<Option<Own>, String> {
        let Some(pid) = env.get(PID) else {
            return Ok(None);
        };
        let pid: u32 = pid.parse().map_err(|_| format!("{PID} is not a number"))?;
        let id = ProcessId::of(pid).ok_or_else(|| format!("the process {pid} of the session can't be looked at"))?;
        Ok(Some(Own {
            process: process(id),
            number: env.get(NUMBER).filter(|n| !n.is_empty()).cloned(),
            program: env.get(PROGRAM).cloned().unwrap_or_else(|| "claude".into()),
        }))
    }

    /// What the list of the sessions says of it now.
    pub fn window(&self, env: &HashMap<String, String>) -> Window {
        let call = ToolCall::new(&self.program)
            .args(["agents", "--json"])
            // clock: matter — a late answer is none: the watcher looks at its session every two seconds
            .timeout(Duration::from_secs(10));
        let ran = call.pass(["CLAUDE_CONFIG_DIR"]).run(env, &mut std::io::sink());
        let list = match &ran {
            Ok(ran) if ran.success => ran.stdout.as_deref().map_err(|_| "the list of the sessions is too long"),
            _ => Err("`claude agents --json` gave no list of the sessions"),
        };
        Window::of(list, self.process.pid)
    }
}

/// Whether `folder` lies in the main checkout at `primary`, and not in another one inside it.
pub fn in_main(primary: &Path, folder: &Path) -> Fact<bool> {
    match Git::new(folder).text(&["rev-parse", "--show-toplevel"]) {
        Ok(top) => Fact::Is(canonical(Path::new(top.trim())) == canonical(primary)),
        // conformance: dropped-error — whoever is refused reads this reason, and `git -C <folder> status` there says more
        Err(_) => Fact::NotKnown("git can't say in which checkout the session works"),
    }
}

/// This process.
///
/// # Errors
/// The system doesn't say when it started.
pub fn me() -> Result<Process, String> {
    let id = ProcessId::of(std::process::id()).ok_or("the system doesn't say when this process started")?;
    Ok(process(id))
}

fn process(id: ProcessId) -> Process {
    Process {
        pid: id.pid(),
        started: id.started().as_micros(),
    }
}

/// The hook's shell and the programs between it and the session `of`: when one of them is gone, nobody hears this one any more. `shell` is the
/// number that the shell gave for itself at `at`: from below, the way up to it can't be followed on Windows, where Git's shell leaves gaps.
///
/// `None`: the shell is gone already, for example because `./dev` built for minutes before.
pub fn between(of: Process, shell: u32, at: i64) -> Option<Vec<ProcessId>> {
    let first = ProcessId::of(shell)?;
    // Somebody else has its number by now: he began after the shell wrote it down. The two clocks may differ by a moment.
    if i64::try_from(first.started().as_micros() / 1_000_000).is_ok_and(|began| began > at + 2) {
        return None;
    }
    let table = snapshot();
    let mut found = vec![first];
    let mut from = shell;
    while let Some(parent) = parent_of(&table, from) {
        if parent == of.pid {
            return Some(found);
        }
        found.extend(identity(&table, parent));
        from = parent;
    }
    // The session is none of them, so nobody knows which ones matter but the first.
    found.truncate(1);
    Some(found)
}

/// Whether all of `them` still run.
pub fn all_run(them: &[ProcessId]) -> Fact<bool> {
    let mut unsure = None;
    for id in them {
        match id.presence_near() {
            Presence::Running => {}
            Presence::Gone => return Fact::Is(false),
            Presence::Unknown => unsure = Some("the system doesn't say whether the hook still runs"),
        }
    }
    unsure.map_or(Fact::Is(true), Fact::NotKnown)
}
