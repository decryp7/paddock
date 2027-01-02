//! A git that a test plays. Every git that [`crate::git_env::run`] starts on the test's own thread ends here, while the test holds a [`Played`].
//! What is played is only the start of the program: the words to git and our reading of its answer are the real ones.
//!
//! Who starts git past that function is refused meanwhile, with the place. **Two starts of the real git are not seen:** those on another
//! thread, because what is played belongs to the test's own, and those of the crates that have their own start (`GitHistory` of
//! `paddock-repo-graph`, and `paddock-run`). A played test must not reach them.
//!
//! [`watch`] is the other way round: the real git answers, and one call, or every call from one on, ends badly. [`recorded`] writes down
//! what git answered there and plays it again.
//!
//! The mock belongs to the test. The thread knows it only by a weak reference, so mockall never ends a test program while a thread ends.

pub(crate) mod objects;
pub(crate) mod recorded;

use paddock_proc::{Outcome, Output, RunError};
use recorded::{Call, Names};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::{Rc, Weak};

/// What a start of git consists of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Order {
    /// The folder git works in, or the checkout whose git folder it is told.
    pub folder: PathBuf,
    /// What git is told beside the command: its options in front of it and its variables. What every git of ours is told
    /// ([`crate::git_env::git`]) is left out; a git without it has a word here that says so.
    pub settings: Vec<String>,
    /// The command and its words.
    pub words: Vec<String>,
    pub input: Option<Vec<u8>>,
}

impl Order {
    /// What `cmd` tells git.
    fn of(cmd: &Command, input: Option<&[u8]>) -> Order {
        let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
        let all: Vec<String> = cmd.get_args().map(text).collect();
        let plain: Vec<&str> = crate::git_env::plain_args().collect();
        let mut settings = Vec::new();
        let own = match all.get(..plain.len()) {
            Some(first) if first == plain => &all[plain.len()..],
            _ => {
                settings.push("without what every git of ours is told".to_string());
                &all[..]
            }
        };
        let mut folder = cmd.get_current_dir().unwrap_or(Path::new("")).to_path_buf();
        let mut words = own.iter();
        while let Some(word) = words.as_slice().first() {
            match word.as_str() {
                "-C" => folder.push(words.nth(1).expect("-C has a folder")),
                "-c" => settings.push(format!("-c {}", words.nth(1).expect("-c has a setting"))),
                _ if word.starts_with("--git-dir=") => {
                    // For a command that works beside the checkout: the checkout is what it asks about.
                    let git_dir = Path::new(&word["--git-dir=".len()..]);
                    folder = git_dir.parent().unwrap_or(Path::new("")).to_path_buf();
                    settings.push("--git-dir".into());
                    words.next();
                }
                _ => break,
            }
        }
        for (name, value) in cmd.get_envs() {
            let (name, Some(value)) = (text(name), value.map(text)) else {
                continue;
            };
            if name.starts_with("GIT_") && !crate::git_env::NEVER_WAITS.contains(&(name.as_str(), value.as_str())) {
                let value = if value == "NUL" { "/dev/null" } else { &value };
                settings.push(format!("{name}={value}"));
            }
        }
        Order {
            folder,
            settings,
            words: words.cloned().collect(),
            input: input.map(<[u8]>::to_vec),
        }
    }
}

/// The one place where a git is started.
#[mockall::automock]
pub(crate) trait Start {
    /// What the program did, or why it could not be started.
    fn start(&self, order: &Order) -> Result<Output, String>;
}

struct Stage {
    git: RefCell<MockStart>,
    /// Orders that got no answer. A panic of the mock may be caught by our own code; this list stays.
    unprepared: RefCell<Vec<Order>>,
    /// Starts past the one function, kept for the same reason.
    past: RefCell<Vec<String>>,
}

thread_local! {
    static NOW: RefCell<Weak<Stage>> = const { RefCell::new(Weak::new()) };
    /// How many [`Aside`] there are.
    static ASIDE: Cell<usize> = const { Cell::new(0) };
}

/// Holds the played git. At its end the test is red when an order had no answer, or when an expected one did not come.
pub(crate) struct Played(Rc<Stage>);

impl Played {
    pub(crate) fn new(git: MockStart) -> Played {
        let stage = Rc::new(Stage {
            git: RefCell::new(git),
            unprepared: RefCell::default(),
            past: RefCell::default(),
        });
        NOW.with_borrow_mut(|now| {
            assert!(now.upgrade().is_none(), "this thread plays a git already");
            *now = Rc::downgrade(&stage);
        });
        Played(stage)
    }
}

impl Drop for Played {
    fn drop(&mut self) {
        NOW.with_borrow_mut(|now| *now = Weak::new());
        // A second panic while one is under way ends the whole test program.
        if std::thread::panicking() {
            return;
        }
        let open = self.0.unprepared.take();
        assert!(open.is_empty(), "nobody prepared an answer for {open:?}");
        let past = self.0.past.take();
        assert!(past.is_empty(), "{past:?}");
        self.0.git.borrow_mut().checkpoint();
    }
}

/// How a call ends badly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bad {
    NotStarted,
    Hangs,
    Signal,
    /// Git did it, and its answer is cut.
    Cut,
    Refuses,
    RefusesWithoutAWord,
    /// Git did it, and also wrote a warning.
    Warns,
    /// Git did it, and nobody hears that.
    DoneAndLost,
    /// Git did it, and then somebody writes [`MEANWHILE`] into the folder that it was asked about.
    Written,
}

/// The file of [`Bad::Written`].
pub(crate) const MEANWHILE: &str = "written-meanwhile.txt";

impl Bad {
    /// The bad answers: all but [`Bad::Written`], where git's answer is good.
    pub(crate) const ALL: [Bad; 8] = [
        Bad::NotStarted,
        Bad::Hangs,
        Bad::Signal,
        Bad::Cut,
        Bad::Refuses,
        Bad::RefusesWithoutAWord,
        Bad::Warns,
        Bad::DoneAndLost,
    ];

    fn end(self, folder: &Path, real: &dyn Fn() -> Result<Output, String>) -> Result<Output, String> {
        let said = |code, err| Ok(Output::fake(Outcome::fake_exit(code), "", err));
        match self {
            Bad::NotStarted => Err("no such program".into()),
            Bad::Hangs => Ok(Output::fake(Outcome::TimedOut, "", "")),
            Bad::Signal => Ok(Output::fake(killed(), "", "")),
            Bad::Cut => real().map(Output::cut_stdout),
            Bad::Refuses => said(128, "fatal: a planted refusal"),
            Bad::RefusesWithoutAWord => said(128, ""),
            Bad::Warns => real().map(|out| {
                let text = out.stdout().bytes().expect("the real answer is whole");
                let text = std::str::from_utf8(text).expect("the real answer is text");
                Output::fake(out.outcome, text, "warning: a planted warning\n")
            }),
            Bad::Written => real().inspect(|_| std::fs::write(folder.join(MEANWHILE), "x").expect("the folder can be written to")),
            Bad::DoneAndLost => real().and_then(|_| said(255, "error: a planted end after the work")),
        }
    }
}

/// A program that a signal ended; Windows knows an exit code instead.
fn killed() -> Outcome {
    #[cfg(unix)]
    let status = std::os::unix::process::ExitStatusExt::from_raw(9);
    #[cfg(windows)]
    let status = std::os::windows::process::ExitStatusExt::from_raw(0xC000_013A);
    Outcome::Exited(status)
}

/// What goes wrong while [`watch`] looks on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Plan {
    /// The number of the call, from 0.
    pub at: usize,
    /// Every later call as well.
    pub and_all_after: bool,
    pub how: Bad,
}

#[derive(Default)]
struct Watch {
    plan: Option<Plan>,
    seen: Vec<String>,
    heard: Heard,
    /// The made-up names of a run that is written down or played again.
    names: Option<Names>,
    /// The calls that are played again. `None`: the real git answers.
    recorded: Option<VecDeque<Call>>,
    /// The calls that came, when they have [`Watch::names`].
    calls: Vec<Call>,
    /// What can't be: a start past the one function, a call that the recording doesn't have. Our own code may catch the panic.
    wrong: Vec<String>,
}

/// A question of a round: its folder, its words, its input, and how often the round had asked the same before. The number, because the same
/// words can ask about another thing: an index of its own, which git is told beside them in a file whose name is new in each round.
type Question = (PathBuf, Vec<String>, Option<Vec<u8>>, usize);

/// What the real git said in earlier rounds, for a test whose every round starts with the same files. A start of git is slow on Windows, so such
/// a test asks each question once.
#[derive(Default)]
pub(crate) struct Heard {
    /// The commands that change something: they are started each time. `None`: every command is.
    changing: Option<&'static [&'static str]>,
    said: Vec<(Question, Output)>,
    /// How often the real git was started.
    pub started: usize,
}

impl Heard {
    /// Everything but the commands `changing` is asked once.
    pub(crate) fn once_but(changing: &'static [&'static str]) -> Heard {
        Heard {
            changing: Some(changing),
            ..Heard::default()
        }
    }
}

thread_local! {
    static WATCHED: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

/// Runs `work` with the real git, but for what `plan` names. The calls that came, in their order: the name of the folder, and the words. Only the calls of this thread are seen.
///
/// It is red when the planned call never came: then nothing was tried.
pub(crate) fn watch<T>(plan: Option<Plan>, work: impl FnOnce() -> T) -> (T, Vec<String>) {
    watch_hearing(&mut Heard::default(), plan, work)
}

/// [`watch`], where the questions in `heard` are answered from there once the real git has answered them.
pub(crate) fn watch_hearing<T>(heard: &mut Heard, plan: Option<Plan>, work: impl FnOnce() -> T) -> (T, Vec<String>) {
    let watch = Watch {
        plan,
        heard: std::mem::take(heard),
        ..Watch::default()
    };
    let (done, watched) = watch_by(watch, work);
    *heard = watched.heard;
    (done, watched.seen)
}

fn watch_by<T>(watch: Watch, work: impl FnOnce() -> T) -> (T, Watch) {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            WATCHED.set(None);
        }
    }
    let plan = watch.plan;
    WATCHED.set(Some(watch));
    let _end = End;
    let done = work();
    let watched = WATCHED.with_borrow_mut(Option::take).expect("somebody else ended the watch");
    assert!(watched.wrong.is_empty(), "{:?}", watched.wrong);
    let seen = &watched.seen;
    if let Some(p) = plan {
        assert!(seen.len() > p.at, "call {} never came, only {seen:?}", p.at);
    }
    if let Some(left) = watched.recorded.as_ref().filter(|left| !left.is_empty()) {
        panic!("these recorded calls never came: {left:?}");
    }
    (done, watched)
}

impl Watch {
    /// The next call: what is planned for it, and its recorded answer when it is played again.
    fn next(&mut self, order: &Order) -> Result<(Option<Plan>, Option<Output>), String> {
        let number = self.seen.len();
        let name = order.folder.file_name().unwrap_or_default().to_string_lossy();
        self.seen.push(format!("{name}: {}", order.words.join(" ")));
        let plan = self.plan.filter(|p| number == p.at || p.and_all_after && number > p.at);
        let Some(recorded) = &mut self.recorded else {
            return Ok((plan, None));
        };
        let names = self.names.as_mut().expect("a recorded run has names");
        let made = names.order(order);
        let call = recorded
            .pop_front()
            .filter(|call| call.order == made)
            .ok_or_else(|| format!("nobody recorded call {number}: {made:?}"))?;
        match call.said {
            Some(said) => Ok((plan, Some(names.said_here(&said).output()))),
            None if plan.is_some() => Ok((plan, None)),
            None => Err(format!("call {number} has no recorded answer: {made:?}")),
        }
    }

    fn replays(&self) -> bool {
        self.recorded.is_some()
    }
}

fn busy() -> bool {
    WATCHED.with_borrow(Option::is_some) || NOW.with_borrow(Weak::upgrade).is_some()
}

/// While it lives, git may be started on this thread although it is played.
struct Aside;

impl Aside {
    fn step() -> Aside {
        ASIDE.set(ASIDE.get() + 1);
        Aside
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        ASIDE.set(ASIDE.get() - 1);
    }
}

/// Runs `f` with the real git: a question of the test's own, none of the code under test.
pub(crate) fn aside<T>(f: impl FnOnce() -> T) -> T {
    let _aside = Aside::step();
    f()
}

/// Refuses a git that is not started by [`crate::git_env::run`] while this thread plays or watches git.
#[track_caller]
pub(crate) fn refuse_a_way_past() {
    if ASIDE.get() > 0 || !busy() {
        return;
    }
    let at = std::panic::Location::caller();
    let why = format!("git is started past `git_env::run` while a test plays it, at {at}");
    WATCHED.with_borrow_mut(|w| {
        if let Some(w) = w {
            w.wrong.push(why.clone());
        }
    });
    if let Some(stage) = NOW.with_borrow(Weak::upgrade) {
        stage.past.borrow_mut().push(why.clone());
    }
    panic!("{why}");
}

/// The git that `make` builds: played when this thread plays one, else what `start` does with it.
pub(crate) fn run(
    make: impl FnOnce() -> Command,
    input: Option<&[u8]>,
    start: impl Fn(Command) -> Result<Output, RunError>,
) -> Result<Output, RunError> {
    let cmd = aside(make);
    if ASIDE.get() > 0 || !busy() {
        return start(cmd);
    }
    let order = Order::of(&cmd, input);
    let cmd = RefCell::new(Some(cmd));
    let real = || start(cmd.take().expect("one call starts git once")).map_err(|e| e.to_string());
    answer(&order, &real).map_err(|why| RunError::Spawn("git".into(), std::io::Error::other(why)))
}

/// The answer to `order`; `real` starts the real git.
fn answer(order: &Order, real: &dyn Fn() -> Result<Output, String>) -> Result<Output, String> {
    let next = WATCHED.with_borrow_mut(|w| w.as_mut().map(|w| (w.replays(), w.next(order))));
    if let Some((replays, next)) = next {
        let (plan, recorded) = next.unwrap_or_else(|why| {
            WATCHED.with_borrow_mut(|w| w.as_mut().expect("it is watched").wrong.push(why.clone()));
            panic!("{why}")
        });
        let asked = RefCell::new(None);
        let git = || {
            let out = match &recorded {
                Some(out) => Ok(out.clone()),
                None => {
                    assert!(!replays, "the recording has no answer that this end needs: {order:?}");
                    hear(order, real)
                }
            };
            *asked.borrow_mut() = out.as_ref().ok().cloned();
            out
        };
        let said = plan.map_or_else(git, |p| p.how.end(&order.folder, &git));
        WATCHED.with_borrow_mut(|w| {
            let w = w.as_mut().expect("it is watched");
            if let Some(names) = &mut w.names {
                let order = names.order(order);
                let said = asked.take().map(|out| names.said(&out));
                w.calls.push(Call { order, said });
            }
        });
        return said;
    }
    let stage = NOW.with_borrow(Weak::upgrade).expect("this thread plays git");
    stage.unprepared.borrow_mut().push(order.clone());
    let said = stage.git.borrow().start(order);
    stage.unprepared.borrow_mut().pop();
    said
}

/// The answer of the real git, or what it said to the same question before ([`Heard`]).
fn hear(order: &Order, real: &dyn Fn() -> Result<Output, String>) -> Result<Output, String> {
    let (question, same, known) = WATCHED.with_borrow_mut(|w| {
        let Watch { seen, heard, .. } = w.as_mut().expect("it is watched");
        let before = seen.iter().filter(|s| Some(*s) == seen.last()).count();
        let question: Question = (order.folder.clone(), order.words.clone(), order.input.clone(), before);
        let same = heard.changing.is_some_and(|c| !c.contains(&order.words[0].as_str()));
        let known = heard.said.iter().find(|(q, _)| same && *q == question).map(|(_, out)| out.clone());
        heard.started += usize::from(known.is_none());
        (question, same, known)
    });
    if let Some(out) = known {
        return Ok(out);
    }
    let out = real()?;
    if same {
        WATCHED.with_borrow_mut(|w| {
            let heard = &mut w.as_mut().expect("it is watched").heard;
            heard.said.push((question, out.clone()));
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Git;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, Mutex};

    fn said(code: u8, out: &str, err: &str) -> Result<Output, String> {
        Ok(Output::fake(Outcome::fake_exit(code), out, err))
    }

    const SEARCH: [&str; 4] = ["grep", "-l", "-e", "x"];

    fn panics(f: impl FnOnce()) -> String {
        let p = catch_unwind(AssertUnwindSafe(f)).unwrap_err();
        p.downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap()
    }

    /// The faults that no real git gives on demand, each through our own reading of the answer.
    #[test]
    fn a_played_git_goes_through_our_own_reading() {
        let folder = Path::new("no such folder");
        for (answer, want) in [
            (said(0, "a.rs\n", ""), Ok("a.rs\n")),
            (said(1, "", ""), Ok("")),
            (said(1, "", "error: 'a.rs': unable to read"), Err("unable to read")),
            (said(128, "", "fatal: bad object"), Err("bad object")),
            (Ok(Output::fake(Outcome::TimedOut, "", "")), Err("")),
            (said(0, "a.rs\n", "").map(Output::cut_stdout), Err("")),
            (Err("no such program".into()), Err("could not be started: no such program")),
        ] {
            let mut git = MockStart::new();
            git.expect_start()
                .withf(move |o| o.words == SEARCH && o.folder == folder)
                .times(1)
                .return_const(answer);
            let _played = Played::new(git);
            let got = Git::new(folder).bytes_or_none(&SEARCH);
            match want {
                Ok(text) => assert_eq!(got.unwrap(), text.as_bytes()),
                Err(why) => assert!(got.unwrap_err().to_string().contains(why), "{why}"),
            }
        }
    }

    /// A fake with a state: what one order did, the next one sees.
    #[test]
    fn a_played_git_can_remember() {
        let refs = Arc::new(Mutex::new(Vec::new()));
        let mut git = MockStart::new();
        let add = refs.clone();
        git.expect_start().withf(|o| o.words[0] == "branch").returning(move |o| {
            add.lock().unwrap().push(o.words[1].clone());
            said(0, "", "")
        });
        git.expect_start()
            .withf(|o| o.words[0] == "for-each-ref")
            .returning(move |_| said(0, &refs.lock().unwrap().join("\n"), ""));
        let _played = Played::new(git);
        let git = Git::new(Path::new("."));
        assert_eq!(git.text(&["for-each-ref"]).unwrap(), "");
        git.text(&["branch", "b"]).unwrap();
        assert_eq!(git.text(&["for-each-ref"]).unwrap(), "b");
    }

    /// An order that nobody prepared is red, also when our own code catches the panic.
    #[test]
    fn an_order_without_an_answer_is_red_even_when_it_was_caught() {
        let why = panics(|| {
            let _played = Played::new(MockStart::new());
            panics(|| drop(Git::new(Path::new(".")).text(&["push", "origin", "x"])));
        });
        assert!(why.contains("nobody prepared") && why.contains("push"), "{why}");
    }

    /// An expected order that never came is red inside its test, and the next test on this thread has the real git again.
    #[test]
    fn a_missing_order_is_red_in_its_own_test() {
        let why = panics(|| {
            let mut git = MockStart::new();
            git.expect_start().times(1).returning(|_| said(0, "", ""));
            let _played = Played::new(git);
        });
        assert!(why.contains("fewer than expected"), "{why}");
        assert!(NOW.with_borrow(Weak::upgrade).is_none());
        assert!(Git::new(Path::new(".")).text(&["--version"]).unwrap().starts_with("git version"));
    }

    /// Whoever starts git without the one function is named, also when our own code catches the panic.
    #[test]
    fn a_way_past_the_one_function_is_refused() {
        let none = std::collections::HashMap::new();
        let ways: [&dyn Fn(); 2] = [&|| drop(crate::git_env::git()), &|| {
            drop(crate::ci_tool::ToolCall::new("git").command(&none));
        }];
        for way in ways {
            way();
            let played = || {
                let _played = Played::new(MockStart::new());
                panics(way);
            };
            for why in [panics(played), panics(|| drop(watch(None, || panics(way))))] {
                assert!(why.contains("past `git_env::run`") && why.contains("git_played.rs"), "{why}");
            }
        }
        // Another program is nobody's git, and a captured call goes the right way.
        let (ran, seen) = watch(None, || {
            drop(crate::ci_tool::ToolCall::new("npm").command(&none));
            crate::ci_tool::ToolCall::new("git")
                .args(["--version"])
                .run(&none, &mut std::io::sink())
        });
        assert!(ran.unwrap().success);
        assert_eq!(seen, [": --version"]);
    }

    /// What git is told beside its words is in the order: two questions that differ only there are two.
    #[test]
    fn an_order_has_what_git_is_told_beside_its_words() {
        let mut cmd = crate::git_env::git();
        cmd.args(["-C", "a", "-c", "core.hooksPath=x", "status", "-c"])
            .env("GIT_INDEX_FILE", "i");
        let order = Order::of(&cmd, Some(b"in"));
        assert_eq!(order.folder, Path::new("a"));
        assert_eq!(order.settings, ["-c core.hooksPath=x", "GIT_INDEX_FILE=i"]);
        assert_eq!(
            (order.words, order.input),
            (vec!["status".into(), "-c".into()], Some(b"in".to_vec()))
        );
        let mut beside = crate::git_env::git();
        beside.args(["-C", "x", "-C", "y", "--git-dir=b/.git", "merge-tree"]);
        assert_eq!(Order::of(&beside, None).folder, Path::new("b"));
        assert!(Order::of(&paddock_proc::command("any"), None).settings[0].starts_with("without"));
    }

    /// The same words are asked again when they came before in the same round: they may ask about another index. A later round hears both.
    #[test]
    fn a_question_is_played_by_its_place_in_the_round() {
        let d = tempfile::tempdir().unwrap();
        crate::base_ref::fixture::git(d.path(), &["init", "-q"]);
        let mut heard = Heard::once_but(&["worktree"]);
        let ask = || Git::new(d.path()).text(&["ls-files", "--others"]).unwrap();
        let round = |heard: &mut Heard| {
            watch_hearing(heard, None, || {
                let first = ask();
                std::fs::write(d.path().join("new"), "x").unwrap();
                let second = ask();
                std::fs::remove_file(d.path().join("new")).unwrap();
                (first, second)
            })
            .0
        };
        let wanted = (String::new(), "new\n".to_string());
        assert_eq!((round(&mut heard), heard.started), (wanted.clone(), 2));
        assert_eq!(
            (round(&mut heard), heard.started),
            (wanted, 2),
            "nothing is started in the second round"
        );
    }

    /// Each bad end is one to our reading, a warning too; and a call that never came is red.
    #[test]
    fn one_call_of_the_real_git_ends_badly() {
        let ask = || {
            let git = Git::new(Path::new("."));
            (git.text(&["--version"]).is_ok(), git.text(&["version"]).is_ok())
        };
        assert_eq!(
            watch(None, ask),
            ((true, true), vec![": --version".to_string(), ": version".to_string()])
        );
        for how in Bad::ALL {
            let one = |at, and_all_after| watch(Some(Plan { at, and_all_after, how }), ask).0;
            assert_eq!(one(0, false), (false, true), "{how:?}");
            assert_eq!(one(0, true), (false, false), "{how:?}");
            assert_eq!(one(1, false), (true, false), "{how:?}");
        }
        let plan = Plan {
            at: 2,
            and_all_after: false,
            how: Bad::Cut,
        };
        assert!(panics(|| drop(watch(Some(plan), ask))).contains("call 2 never came"));
        assert!(ask().0, "the next test has the real git again");
    }
}
