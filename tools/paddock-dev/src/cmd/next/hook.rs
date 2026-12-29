use super::{Look, asker, look, settings, zoned};
use crate::ci_runs::{SERVER, time::now_secs};
use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use crate::next::claude::{Claude, Happened, heard};
use crate::next::folder::{Folder, runs_now};
use crate::next::session::{Own, all_run, between, me};
use crate::next::watch::{PAUSE, Settings, World, claim, watch};
use crate::worktree::git::Repo;
use devkit_next::{Answer, Event, Fact, Judged, Silence, TurnEnd, helpers};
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
}

/// How it ends when the session has to be woken. The hook's line turns it into the 2 that Claude Code waits for: `./dev` itself ends with a 2
/// after a mistake in the command line.
const WAKE: i32 = 93;

/// The input holds the last answer and the tasks, never more than a few MB.
const MOST: u64 = 64 * 1024 * 1024;

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    match hear(args) {
        Ok(None) => Flow::Exit(0),
        Ok(Some(words)) => match writeln!(io.out, "{words}").and_then(|()| io.out.flush()) {
            Ok(()) => Flow::Exit(WAKE),
            Err(e) => Flow::Report(Err(CliError::failure(format!("the words can't be printed: {e}")))),
        },
        Err(why) => Flow::Report(Err(CliError::failure(why))),
    }
}

/// The words that wake the session; `None`: there is no reason to.
fn hear(args: Args) -> Result<Option<String>, String> {
    let mut input = Vec::new();
    let read = std::io::stdin().take(MOST).read_to_end(&mut input);
    read.map_err(|e| format!("the input can't be read: {e}"))?;
    let heard = heard(&String::from_utf8_lossy(&input))?;
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    // says-none: Claude Code names itself to every hook, so this is an error.
    let own = Own::of(&env)?.ok_or("no session of Claude Code started this")?;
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
        before: between(own.process),
        end: TurnEnd {
            at: at.unwrap_or_else(now_secs),
            helpers: helping.clone().unwrap_or(Fact::HasNone),
        },
        own,
        env,
        repo,
        log: &log,
        noted: RefCell::default(),
    };
    let ask = || {
        let window = real.own.window(&real.env);
        let asker = asker(&real.own, heard.session.clone(), &window, &real.repo.primary, at);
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
    Ok(claim(&real, &ask).then(|| watch(&folder, me, &real)).flatten())
}

/// This machine, for the watcher.
struct Real<'a> {
    own: Own,
    env: HashMap<String, String>,
    repo: Repo,
    /// The programs between this one and the session.
    before: Vec<ProcessId>,
    end: TurnEnd,
    log: &'a dyn Fn(&str),
    /// What was wrong at the last look, by its kind: the same line every five minutes hides the others.
    noted: RefCell<HashMap<&'static str, String>>,
}

impl Real<'_> {
    fn note(&self, kind: &'static str, line: String) {
        let mut noted = self.noted.borrow_mut();
        if noted.get(kind) != Some(&line) {
            if !line.is_empty() {
                (self.log)(&line);
            }
            noted.insert(kind, line);
        }
    }

    fn look(&self, silence: Silence) -> Result<Look, CliError> {
        let here = Here::open()?;
        let session = Claude {
            end: Fact::Is(self.end.clone()),
            window: &self.own.window(&self.env),
        };
        let helpers = helpers(&session, here.now.secs);
        look(&here, (SERVER, crate::ci_server::REPO), silence, helpers)
    }
}

impl World for Real<'_> {
    fn now(&self) -> i64 {
        now_secs()
    }

    fn minute(&self) -> u16 {
        zoned(now_secs()).map_or(0, |t| {
            u16::from(t.hour().unsigned_abs()) * 60 + u16::from(t.minute().unsigned_abs())
        })
    }

    fn session(&self) -> Fact<bool> {
        runs_now(self.own.process)
    }

    fn hook(&self) -> Fact<bool> {
        all_run(&self.before)
    }

    fn settings(&self, last: Settings) -> Settings {
        let (set, wrong) = settings(&self.repo.git(), last, |_| ());
        let wrong: Vec<String> = wrong
            .iter()
            .map(|(key, why)| format!("{key} keeps its last value: {why}"))
            .collect();
        self.note("settings", wrong.join("; "));
        set
    }

    fn judged(&self, silence: Silence) -> Judged {
        match self.look(silence) {
            Ok(look) => {
                self.note("look", String::new());
                look.judged
            }
            Err(e) => {
                self.note("look", format!("only the check-in is left: {}", e.text()));
                Judged::default()
            }
        }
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
