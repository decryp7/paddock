use super::{asker, settings, zoned};
use crate::ci_runs::{SERVER, time::now_secs};
use crate::ci_tool::ToolCall;
use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use crate::git::Git;
use crate::next::claude::{Claude, Happened, Window, heard};
use crate::next::folder::{Folder, runs_now};
use crate::next::look::{Ask, Looked, UnderWay, end_with, tell};
use crate::next::session::{Own, all_run, ask_again, between, me};
use crate::next::watch::{PAUSE, Settings, World, claim, watch};
use crate::worktree::git::Repo;
use devkit_next::{Answer, Event, Fact, Judged, Process, Silence, TurnEnd, helpers};
use paddock_cli::CliError;
use paddock_proc::ProcessId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// What a hook of Claude Code starts at the end of a turn: it watches over the session.
///
/// It reads the input of the hooks Stop, StopFailure and Interrupt. After a Stop it goes on running and ends with 93 when the session has to be
/// woken; the words for that are then all that stands on its standard output. In every other case it ends with 0 and prints nothing, or says on
/// its error output what is wrong.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// When the hook began, in seconds since 1970, as `date +%s` prints it. Without it nobody knows which of two hooks was the later one.
    #[arg(long, value_name = "SECONDS")]
    at: Option<String>,
    /// The process that runs the hook's line. The watcher ends when it is gone, since nobody hears it then.
    #[arg(long, value_name = "PID")]
    shell: Option<u32>,
    /// What the watcher starts for itself: it looks once, asked on the standard input, and answers on the standard output.
    #[arg(long, hide = true, conflicts_with_all = ["at", "shell"])]
    look: bool,
}

/// How it ends when the session has to be woken. The hook's line turns it into the 2 that Claude Code waits for: `./dev` itself ends with a 2
/// after a mistake in the command line.
const WAKE: i32 = 93;

/// The input holds the last answer and the tasks, never more than a few MB.
const MOST: u64 = 64 * 1024 * 1024;

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    if args.look {
        return match answer(io) {
            Ok(()) => Flow::Exit(0),
            Err(why) => Flow::Report(Err(CliError::failure(why))),
        };
    }
    match hear(args) {
        Ok(None) => Flow::Exit(0),
        Ok(Some(words)) => match writeln!(io.out, "{words}").and_then(|()| io.out.flush()) {
            Ok(()) => Flow::Exit(WAKE),
            Err(e) => Flow::Report(Err(CliError::failure(format!("the words can't be printed: {e}")))),
        },
        Err(why) => Flow::Report(Err(CliError::failure(why))),
    }
}

fn input() -> Result<String, String> {
    let mut input = Vec::new();
    let read = std::io::stdin().take(MOST).read_to_end(&mut input);
    read.map_err(|e| format!("the input can't be read: {e}"))?;
    Ok(String::from_utf8_lossy(&input).into_owned())
}

fn session(env: &HashMap<String, String>) -> Result<Own, String> {
    // says-none: Claude Code names itself to every hook, so this is an error.
    Own::of(env)?.ok_or_else(|| "no session of Claude Code started this".into())
}

/// One look for a watcher, which waits for the answer on the other side.
fn answer(io: &mut Io<'_>) -> Result<(), String> {
    let ask: Ask = serde_json::from_str(&input()?).map_err(|e| format!("the watcher's question can't be read: {e}"))?;
    end_with(ask.watcher);
    let root = std::env::current_dir().map_err(|e| format!("the current folder can't be read: {e}"))?;
    // The reason lives as long as this program, which ends after one look.
    let helpers = ask.helpers.map_or_else(|why| Fact::NotKnown(why.leak()), Fact::Is);
    let repo = Repo::discover(&root).map(Repo::for_one_look);
    let set = || {
        let git = repo.as_ref().map_or_else(|_| Git::owned(&root), Repo::git);
        let (set, wrong) = settings(&git, ask.last, |_| ());
        let wrong = wrong.iter().map(|(key, why)| format!("{key} keeps its last value: {why}"));
        (set, wrong.collect::<Vec<_>>().join("; "))
    };
    tell(io.out, minute, set, |silence| {
        let repo = repo.as_ref().map_err(ToString::to_string)?;
        judged(repo.clone(), helpers, silence)
    })
}

/// The words that wake the session; `None`: there is no reason to.
fn hear(args: Args) -> Result<Option<String>, String> {
    // Without it the watcher would judge a shell of its own, and not hear when the real one is gone.
    let shell = args.shell;
    let shell =
        shell.ok_or("the hook's line doesn't name its shell, so it is an older one. Next: get the new line with `./dev next settings`")?;
    let heard = heard(&input()?)?;
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let own = session(&env)?;
    let me = me()?;
    let (event, helping) = match heard.what {
        Happened::Nothing => return Ok(None),
        Happened::Failed => (Event::Failed, None),
        Happened::Paused(why) => (Event::Paused(why), None),
        Happened::TurnEnded { helpers, jobs } => {
            let jobs = jobs.is().copied();
            let event = Event::TurnEnded {
                helpers: helpers.clone(),
                jobs,
                watcher: me,
            };
            (event, Some(helpers))
        }
    };
    let root = std::env::current_dir().map_err(|e| format!("the current folder can't be read: {e}"))?;
    let repo = Repo::discover(&root).map_err(|e| e.to_string())?;
    let folder = Folder::of(&repo.primary)?;
    // An odd time is said and counts as none.
    let at = args.at.as_deref().and_then(|text| text.trim().parse::<i64>().ok());
    let log = |line: &str| {
        if let Err(why) = folder.log(now_secs(), line) {
            eprintln!("{why}");
        }
    };
    if at.is_none() {
        // says-none: what the argument held.
        log("the hook gave no time that can be read, so the order of the hooks is not known");
    }
    let real = Real {
        shell: (shell, at.unwrap_or_else(now_secs)),
        before: between(own.process, shell, at.unwrap_or_else(now_secs)).into(),
        end: TurnEnd {
            at: at.unwrap_or_else(now_secs),
            helpers: helping.clone().unwrap_or(Fact::HasNone),
        },
        me,
        own,
        env,
        repo,
        log: &log,
        under_way: RefCell::default(),
    };
    let ask = || {
        // An Esc is noted at once. The list of the sessions can take 10 seconds.
        let window = helping.is_some().then(|| real.own.window(&real.env));
        let asker = asker(&real.own, heard.session.clone(), window.as_ref(), &real.repo.primary, at);
        folder.change(&asker, event.clone(), &now_secs, &mut |line| eprintln!("{line}"))
    };
    if helping.is_none() {
        match ask()? {
            Answer::Mine => log("the session is paused, or its turn failed"),
            Answer::NotKnown(why) => log(&format!("a pause or a failed turn is not noted: {why}")),
            // Only the watched session has something to stop.
            Answer::Others | Answer::Free | Answer::MayNot | Answer::Overtaken => {}
        }
        return Ok(None);
    }
    if !claim(&real, &ask) {
        return Ok(None);
    }
    let before = real.before.borrow();
    let chain = before.is().into_iter().flatten().map(ToString::to_string).collect::<Vec<_>>();
    log(&format!(
        "the hook's shell and what is above it, up to the session {}: {}",
        real.own.process.pid,
        chain.join(", ")
    ));
    drop(before);
    Ok(watch(&folder, me, &real))
}

/// This machine, for the watcher.
struct Real<'a> {
    me: Process,
    own: Own,
    env: HashMap<String, String>,
    repo: Repo,
    /// The programs that would tell the session, as [`between`] says.
    before: RefCell<Fact<Vec<ProcessId>>>,
    /// The number of the hook's shell, and when it said it.
    shell: (u32, i64),
    end: TurnEnd,
    log: &'a dyn Fn(&str),
    under_way: RefCell<Option<UnderWay>>,
}

/// What stands still, while so many `helpers` work in the session.
fn judged(repo: Repo, helpers: Fact<usize>, silence: Silence) -> Result<Judged, String> {
    let here = Here::in_repo(repo).map_err(|e| e.text())?;
    let look = super::look(&here, (SERVER, crate::ci_server::REPO), silence, helpers);
    look.map(|l| l.judged).map_err(|e| e.text())
}

fn minute() -> u16 {
    zoned(now_secs()).map_or(0, |t| {
        u16::from(t.hour().unsigned_abs()) * 60 + u16::from(t.minute().unsigned_abs())
    })
}

impl World for Real<'_> {
    fn now(&self) -> i64 {
        now_secs()
    }

    fn minute(&self) -> u16 {
        minute()
    }

    fn session(&self) -> Fact<bool> {
        runs_now(self.own.process)
    }

    fn hook(&self) -> Fact<bool> {
        let mut before = self.before.borrow_mut();
        match ask_again(&mut before, || between(self.own.process, self.shell.0, self.shell.1)) {
            Fact::Is(them) => all_run(them),
            Fact::HasNone => Fact::Is(false),
            Fact::NotKnown(why) => Fact::NotKnown(why),
        }
    }

    fn begin(&self, last: Settings) {
        // Only a turn that ended without helpers may have begun one since.
        let window = match self.end.helpers {
            Fact::Is(0) => self.own.window(&self.env),
            _ => Window::of(Err("nobody asked for the list of the sessions"), 0),
        };
        let session = Claude {
            end: Fact::Is(self.end.clone()),
            window: &window,
        };
        let ask = Ask {
            last,
            helpers: match helpers(&session, now_secs()) {
                Fact::Is(n) => Ok(n),
                Fact::HasNone => Ok(0),
                Fact::NotKnown(why) => Err(why.into()),
            },
            watcher: (self.me.pid, self.me.started),
        };
        // It is this program again, so it gets all that this one got.
        let call = crate::tool_cache::self_exe().map_err(|e| e.to_string()).map(|exe| {
            let call = ToolCall::new(exe.to_string_lossy());
            call.args(["next", "hook", "--look"]).pass(self.env.keys())
        });
        *self.under_way.borrow_mut() = Some(UnderWay::begin(call, &ask, self.env.clone()));
    }

    fn looked(&self) -> Option<Looked> {
        self.under_way.borrow().as_ref()?.looked()
    }

    fn may_wake(&self) -> Fact<bool> {
        self.own.window(&self.env).may_wake()
    }

    fn rest(&self) {
        std::thread::sleep(PAUSE);
    }

    fn log(&self, line: &str) {
        (self.log)(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the system could not say at the start of the watcher may be readable by now. Otherwise nobody would notice the end of the shell.
    #[test]
    fn a_shell_that_could_not_be_looked_at_is_looked_at_again() {
        let dir = tempfile::tempdir().unwrap();
        let init = crate::git_env::git().arg("-C").arg(dir.path()).args(["init", "-q"]).status();
        assert!(init.unwrap().success());
        let shell = std::process::id();
        let env = HashMap::from([("CLAUDE_PID".to_string(), shell.to_string())]);
        let real = |at: i64| Real {
            me: me().unwrap(),
            own: Own::of(&env).unwrap().unwrap(),
            env: env.clone(),
            repo: Repo::discover(dir.path()).unwrap(),
            before: RefCell::new(Fact::NotKnown("busy")),
            shell: (shell, at),
            end: TurnEnd {
                at,
                helpers: Fact::HasNone,
            },
            log: &|_| (),
            under_way: RefCell::default(),
        };
        assert_eq!(real(now_secs()).hook(), Fact::Is(true));
        // Before this process began, somebody else had its number.
        assert_eq!(real(1).hook(), Fact::Is(false));
    }
}
