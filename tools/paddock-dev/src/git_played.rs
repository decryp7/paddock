//! A git that a test plays. Every git that [`crate::git::Git`] starts on the test's own thread ends here, while the test holds a [`Played`].
//! What is played is only the start of the program: the words to git and our reading of its answer are the real ones.
//! On another thread the real git starts, and so it does for code that starts git without [`crate::git::Git`]: nothing says so yet.
//!
//! [`watch`] is the other way round: the real git answers, and one call, or every call from one on, ends badly.
//!
//! The mock belongs to the test. The thread knows it only by a weak reference, so mockall never ends a test program while a thread ends.

use paddock_proc::{Outcome, Output};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

/// What a start of git consists of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Order {
    /// The words that our code gives; the settings of every git of ours come in front of them later.
    pub words: Vec<String>,
    pub folder: PathBuf,
    pub input: Option<Vec<u8>>,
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
}

thread_local! {
    static NOW: RefCell<Weak<Stage>> = const { RefCell::new(Weak::new()) };
}

/// Holds the played git. At its end the test is red when an order had no answer, or when an expected one did not come.
pub(crate) struct Played(Rc<Stage>);

impl Played {
    pub(crate) fn new(git: MockStart) -> Played {
        let stage = Rc::new(Stage {
            git: RefCell::new(git),
            unprepared: RefCell::default(),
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
            Bad::NotStarted => Err("could not run: no such program".into()),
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
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            WATCHED.set(None);
        }
    }
    WATCHED.set(Some(Watch {
        plan,
        seen: Vec::new(),
        heard: std::mem::take(heard),
    }));
    let _end = End;
    let done = work();
    let Watch { seen, heard: now, .. } = WATCHED.with_borrow_mut(Option::take).expect("somebody else ended the watch");
    *heard = now;
    if let Some(p) = plan {
        assert!(seen.len() > p.at, "call {} never came, only {seen:?}", p.at);
    }
    (done, seen)
}

/// The played answer to a git with `words` in `folder`; `real` starts the real one. `None`: this thread plays no git.
pub(crate) fn answer(
    words: &[&str],
    folder: &Path,
    input: Option<&[u8]>,
    real: &dyn Fn() -> Result<Output, String>,
) -> Option<Result<Output, String>> {
    let watched = WATCHED.with_borrow_mut(|w| {
        w.as_mut().map(|w| {
            let number = w.seen.len();
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            w.seen.push(format!("{name}: {}", words.join(" ")));
            w.plan.filter(|p| number == p.at || p.and_all_after && number > p.at)
        })
    });
    if let Some(plan) = watched {
        let real = || hear(words, folder, input, real);
        return Some(plan.map_or_else(&real, |p| p.how.end(folder, &real)));
    }
    let stage = NOW.with_borrow(Weak::upgrade)?;
    let order = Order {
        words: words.iter().map(|w| w.to_string()).collect(),
        folder: folder.to_path_buf(),
        input: input.map(<[u8]>::to_vec),
    };
    stage.unprepared.borrow_mut().push(order.clone());
    let said = stage.git.borrow().start(&order);
    stage.unprepared.borrow_mut().pop();
    Some(said)
}

/// The answer of the real git, or what it said to the same question before ([`Heard`]).
fn hear(words: &[&str], folder: &Path, input: Option<&[u8]>, real: &dyn Fn() -> Result<Output, String>) -> Result<Output, String> {
    let (question, same, known) = WATCHED.with_borrow_mut(|w| {
        let Watch { seen, heard, .. } = w.as_mut().expect("it is watched");
        let before = seen.iter().filter(|s| Some(*s) == seen.last()).count().min(1);
        let words: Vec<String> = words.iter().map(ToString::to_string).collect();
        let same = heard.changing.is_some_and(|c| !c.contains(&words[0].as_str()));
        let question: Question = (folder.to_path_buf(), words, input.map(<[u8]>::to_vec), before);
        let known = heard.said.iter().find(|(q, _)| same && *q == question).map(|(_, out)| out.clone());
        heard.started += usize::from(known.is_none());
        (question, same, known)
    });
    if let Some(out) = known {
        return Ok(out);
    }
    let out = real()?;
    if same {
        WATCHED.with_borrow_mut(|w| w.as_mut().expect("it is watched").heard.said.push((question, out.clone())));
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
            (Err("could not run: no such program".into()), Err("could not run: no such program")),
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
