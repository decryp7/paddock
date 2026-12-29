//! The session of Claude Code around this process: who it is, whether it may be watched and woken, and whether it is still there.

use super::claude::Window;
use crate::ci_tool::ToolCall;
use crate::git::Git;
use crate::worktree::git::canonical;
use devkit_next::{Fact, Process};
use paddock_proc::{Presence, ProcessId, identity, parent_of, snapshot};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{TryRecvError, channel};
use std::time::{Duration, Instant};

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
/// ends with 1, which stops no turn (Claude Code says at the next prompt that a stop hook failed), and says why in a file of this person, because there is no project to keep it in.
///
/// Every other error is kept with the project ([`super::folder::Folder::heard`]). All its windows share that file, and a watcher writes there
/// for hours. So the line empties it, and everybody writes at its end. It is emptied by `true` and not by `:`, with which some shells end with 2
/// when the file can't be opened.
pub const LINE: &str = concat!(
    "at=$(date +%s); s=$(cat /proc/$$/winpid 2>/dev/null || echo $$); p=\"$CLAUDE_PROJECT_DIR\"; ",
    "{ [ -n \"$p\" ] && cd \"$p/\" && t=$(git rev-parse --show-toplevel) && cd \"$t\" && ",
    "d=\"${PADDOCK_PREPUSH_STATE:-$(git rev-parse --path-format=absolute --git-common-dir)/paddock-pre-push}/next\"; } 2>/dev/null || ",
    "{ h=\"${PADDOCK_DEV_HOME:-$HOME/.paddock-dev}\"; mkdir -p \"$h\"; ",
    // says-none: the shell line says that the project was not found.
    // Git says what is wrong in its first line. Advice may follow, and the page shows one line.
    "echo \"$(date '+%d %b %H:%M'): no project is at CLAUDE_PROJECT_DIR, which is '$p': $({ cd \"$p/\" && git rev-parse --show-toplevel; } 2>&1 | head -n 1)\" ",
    ">\"$h/next-hook.err\"; exit 1; }; ",
    "mkdir -p \"$d\"; e=\"$d/hook.err\"; true >\"$e\"; ",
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
    /// The process it names has ended or can't be looked at.
    pub fn of(env: &HashMap<String, String>) -> Result<Option<Own>, String> {
        let Some(pid) = env.get(PID) else {
            return Ok(None);
        };
        let pid: u32 = pid.parse().map_err(|_| format!("{PID} is not a number"))?;
        // conformance: pid-liveness — only the words of the error: the pid gave no identity, so there is none to ask
        let id = ProcessId::of(pid).ok_or_else(|| match paddock_proc::presence(pid) {
            Presence::Gone => format!("the process {pid} of the session has ended"),
            Presence::Running | Presence::Unknown => format!("the process {pid} of the session can't be looked at"),
        })?;
        Ok(Some(Own {
            process: process(id),
            number: env.get(NUMBER).filter(|n| !n.is_empty()).cloned(),
            program: env.get(PROGRAM).cloned().unwrap_or_else(|| "claude".into()),
        }))
    }

    /// What the list of the sessions says of it now.
    pub fn window(&self, env: &HashMap<String, String>) -> Window {
        let call = ToolCall::new(&self.program).args(["agents", "--json"]).pass(["CLAUDE_CONFIG_DIR"]);
        let began = Instant::now();
        // clock: matter — a late answer is none: the watcher looks at its session every two seconds
        let list = list(&mut call.command(env), || began.elapsed() > Duration::from_secs(10));
        Window::of(list.as_deref().map_err(|why| *why), self.process.pid)
    }
}

/// What the harness prints about its sessions, until `late` holds.
///
/// Then only the program itself is ended, never what it started. The harness has a service in the background that all sessions share, and nobody
/// says whether this question can start it (<https://code.claude.com/docs/en/agent-view>, read on 29 December 2026; five questions started
/// nothing on that day). For the same reason a look, which is ended with all below it, doesn't ask this.
fn list(call: &mut std::process::Command, late: impl Fn() -> bool) -> Result<String, &'static str> {
    // says-none: an error, and the reason goes with it.
    const NONE: &str = "`claude agents --json` gave no list of the sessions";
    const MOST: u64 = 1024 * 1024;
    let none = |why: String| {
        eprintln!("{NONE}: {why}");
        NONE
    };
    let call = call.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = call.spawn().map_err(|e| none(e.to_string()))?;
    let (tell, answer) = channel();
    let out = child.stdout.take();
    std::thread::spawn(move || {
        let mut text = String::new();
        let read = out.map_or(Ok(0), |out| out.take(MOST + 1).read_to_string(&mut text));
        if tell.send(read.map(|_| text)).is_err() {
            // It came too late, and that is said already.
        }
    });
    let (mut text, mut end) = (None, None);
    let (text, end) = loop {
        if text.is_none() {
            text = match answer.try_recv() {
                Ok(read) => Some(read),
                Err(TryRecvError::Empty) => None,
                Err(e) => return Err(none(format!("its reader broke off: {e}"))),
            };
        }
        end = match end {
            None => child.try_wait().map_err(|e| none(e.to_string()))?,
            some => some,
        };
        match (text, end) {
            (Some(text), Some(end)) => break (text, end),
            (_, ended) if late() => {
                if ended.is_none() {
                    child.kill().and_then(|()| child.wait()).map_err(|e| none(e.to_string()))?;
                }
                return Err(none("it took too long and was ended. What it started may still run".into()));
            }
            (some, _) => text = some,
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = text.map_err(|e| none(e.to_string()))?;
    match text.len() as u64 > MOST {
        true => Err("the list of the sessions is too long"),
        false if !end.success() => Err(none(end.to_string())),
        false => Ok(text),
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
/// `HasNone`: the shell is gone already, for example because `./dev` built for minutes before, or somebody else has its number by now.
pub fn between(of: Process, shell: u32, at: i64) -> Fact<Vec<ProcessId>> {
    const UNREAD: &str = "the system doesn't say whether the hook's shell still runs";
    // The shell began before it wrote its number down, so before the end of that second.
    match ProcessId::recorded_presence(shell, at.saturating_mul(1_000).saturating_add(999)) {
        Presence::Running => {}
        Presence::Gone => return Fact::HasNone,
        Presence::Unknown => return Fact::NotKnown(UNREAD),
    }
    let Some(first) = ProcessId::of(shell) else {
        return Fact::NotKnown(UNREAD);
    };
    let table = snapshot();
    let mut found = vec![first];
    let mut from = shell;
    while let Some(parent) = parent_of(&table, from) {
        if parent == of.pid {
            return Fact::Is(found);
        }
        found.extend(identity(&table, parent));
        from = parent;
    }
    // The session is none of them, so nobody knows which ones matter but the first.
    found.truncate(1);
    Fact::Is(found)
}

/// `held`, asked once more while it is not known: what couldn't be read once may be readable by now.
pub fn ask_again<T>(held: &mut Fact<T>, ask: impl FnOnce() -> Fact<T>) -> &Fact<T> {
    if let Fact::NotKnown(_) = held {
        *held = ask();
    }
    held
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A number is given out again. Whoever began after the shell wrote its own down is not the shell.
    #[test]
    fn a_number_that_somebody_else_has_by_now_is_not_the_shell() {
        let own = std::process::id();
        let me = ProcessId::of(own).unwrap();
        let began = i64::try_from(me.started().as_micros() / 1_000_000).unwrap();
        // The session is none of its parents.
        let nobody = Process { pid: u32::MAX, started: 1 };
        assert_eq!(between(nobody, own, began), Fact::Is(vec![me]));
        assert_eq!(between(nobody, own, began - 10), Fact::HasNone);
    }

    #[test]
    fn what_was_not_known_once_is_asked_again() {
        let mut held = Fact::NotKnown("busy");
        assert_eq!(*ask_again(&mut held, || Fact::NotKnown("busy still")), Fact::NotKnown("busy still"));
        assert_eq!(*ask_again(&mut held, || Fact::Is(3)), Fact::Is(3));
        assert_eq!(*ask_again(&mut held, || panic!("it is known")), Fact::Is(3));
    }

    /// The harness may have begun something that all sessions share, so only the question itself is ended.
    #[cfg(unix)]
    #[test]
    fn a_late_list_ends_the_question_and_nothing_below_it() {
        let dir = tempfile::tempdir().unwrap();
        let sh = ToolCall::new("sh").cwd(dir.path()).args([
            "-c",
            "sh -c 'touch there; for i in $(seq 300); do [ -f go ] && touch lived && exit; sleep 0.1; done' >/dev/null & sleep 40; touch slept",
        ]);
        let there = |name: &str| dir.path().join(name).try_exists().unwrap();
        let ended = list(&mut sh.command(&crate::process_env::vars().collect()), || there("there"));
        assert_eq!(ended, Err("`claude agents --json` gave no list of the sessions"));
        std::fs::write(dir.path().join("go"), "").unwrap();
        paddock_testkit::wait::wait_until("the program below it goes on", || there("lived"));
        assert!(!there("slept"));
    }
}
