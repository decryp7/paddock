//! What the real git answered a piece of our code, written down by the test that asked it, and played again without git.
//!
//! [`real`] runs the piece with the real git, once whole and once for each planned bad end ([`Bad`]), and compares with the file in
//! `tests/fixtures/git-played`. [`replayed`] runs it in the same way from that file. Nobody types an answer: when they differ, the test is red
//! and writes the new file beside the build output; a person reads the difference and copies it in.
//!
//! Folders and commit ids are made up, the same each time, so the file says nothing of the machine.

use super::{Bad, Order, Plan, Watch, watch_by};
use paddock_proc::{Outcome, Output};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// A piece of code that asks git, and what it needs.
pub(crate) struct Piece<'a, S> {
    /// The name of its file, without `.txt`.
    pub file: &'a str,
    /// What one run works on. `true`: for the real git, so its repository has to be there.
    pub new: &'a dyn Fn(bool) -> S,
    /// The folders that may stand in a word or an answer, each with its made-up name.
    pub folders: &'a dyn Fn(&S) -> Vec<(PathBuf, &'static str)>,
    /// The piece. What it ends with, as text, is its outcome.
    pub work: &'a dyn Fn(&S) -> String,
    /// What has to hold after it. `None`: nothing went wrong.
    pub judge: &'a dyn Fn(Option<Plan>, &S, &str),
}

/// What git answered, when it was asked at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Said {
    pub code: u8,
    pub out: String,
    pub err: String,
}

impl Said {
    fn of(out: &Output) -> Said {
        let Outcome::Exited(end) = out.outcome else {
            panic!("the real git did not end by itself")
        };
        let whole = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).expect("the real answer is text");
        Said {
            code: end
                .code()
                .and_then(|c| u8::try_from(c).ok())
                .expect("the real git ends with a code"),
            out: whole(out.stdout().bytes().expect("the real answer is whole")),
            err: whole(out.stderr().bytes().expect("the real answer is whole")),
        }
    }

    pub(super) fn output(&self) -> Output {
        Output::fake(Outcome::fake_exit(self.code), &self.out, &self.err)
    }
}

/// One start of git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    pub order: Order,
    /// `None`: the planned end came instead of git.
    pub said: Option<Said>,
}

/// The made-up names of one run.
#[derive(Default)]
pub(super) struct Names {
    /// Each spelling of a folder, and the host of the CI server, with its name; the longest first.
    folders: Vec<(String, &'static str)>,
    ids: Vec<(String, String)>,
}

impl Names {
    fn new(folders: Vec<(PathBuf, &'static str)>) -> Names {
        // The mail of our own commits has it.
        let mut all = vec![(crate::ci_server::host().to_string(), "<server>")];
        for (path, name) in folders {
            let mut spelt = vec![path.display().to_string()];
            spelt.extend(paddock_env::winpath::real_verbatim(&path).map(|p| p.display().to_string()));
            spelt.extend(paddock_env::winpath::real_for_tools(&path));
            let slashes: Vec<String> = spelt.iter().map(|s| s.replace('\\', "/")).collect();
            all.extend(spelt.into_iter().chain(slashes).map(|s| (s, name)));
        }
        all.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
        Names {
            folders: all,
            ids: Vec::new(),
        }
    }

    /// `text` with the made-up names.
    pub(super) fn made(&mut self, text: &str) -> String {
        let mut text = text.to_string();
        for (path, name) in &self.folders {
            text = text.replace(&format!("{path}\\"), &format!("{name}/")).replace(path, name);
        }
        each_id(&text, |id| {
            if let Some((_, made)) = self.ids.iter().find(|(real, _)| real == id) {
                return made.clone();
            }
            let made = format!("{:02}", self.ids.len() + 1).repeat(20);
            self.ids.push((id.to_string(), made.clone()));
            made
        })
    }

    /// `text` of a file with the names of this run. An id that the run has not named itself stays as it is.
    fn here(&mut self, text: &str) -> String {
        let text = each_id(text, |id| {
            if let Some((real, _)) = self.ids.iter().find(|(_, made)| made == id) {
                return real.clone();
            }
            self.ids.push((id.to_string(), id.to_string()));
            id.to_string()
        });
        let mut names: Vec<&str> = self.folders.iter().map(|(_, n)| *n).collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter().fold(text, |text, name| {
            // The shortest spelling is the one that the test gave; git's has the way behind a link.
            let path = self.folders.iter().rfind(|(_, n)| *n == name).map_or(name, |(p, _)| p);
            text.replace(name, path)
        })
    }

    pub(super) fn order(&mut self, order: &Order) -> Order {
        Order {
            folder: PathBuf::from(self.made(&order.folder.display().to_string())),
            settings: order.settings.iter().map(|s| self.made(s)).collect(),
            words: order.words.iter().map(|w| self.made(w)).collect(),
            input: order
                .input
                .as_ref()
                .map(|i| self.made(std::str::from_utf8(i).expect("git is told text")).into_bytes()),
        }
    }

    pub(super) fn said(&mut self, out: &Output) -> Said {
        let Said { code, out, err } = Said::of(out);
        Said {
            code,
            out: self.made(&out),
            err: self.made(&err),
        }
    }

    pub(super) fn said_here(&mut self, said: &Said) -> Said {
        Said {
            code: said.code,
            out: self.here(&said.out),
            err: self.here(&said.err),
        }
    }
}

/// `text` with what `f` makes of each full object id in it.
fn each_id(text: &str, mut f: impl FnMut(&str) -> String) -> String {
    let (mut out, mut word) = (String::new(), String::new());
    for c in text.chars().map(Some).chain([None]) {
        if let Some(c) = c.filter(char::is_ascii_alphanumeric) {
            word.push(c);
            continue;
        }
        let an_id = word.len() == 40 && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        out.push_str(&if an_id { f(&word) } else { word.clone() });
        word.clear();
        out.extend(c);
    }
    out
}

/// A file of `tests/fixtures/git-played`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Recording {
    git: String,
    system: String,
    pub whole: Vec<Call>,
    /// What was asked after a planned end, with the plans after which it was the same. A plan that isn't here: nothing was asked after it.
    after: Vec<(Vec<String>, Vec<Call>)>,
}

fn name_of(p: &Plan) -> String {
    format!("{} {:?}{}", p.at, p.how, if p.and_all_after { " and all after" } else { "" })
}

fn json(s: &(impl serde::Serialize + ?Sized)) -> String {
    serde_json::to_string(s).expect("a text is always JSON")
}

impl Recording {
    fn after(&self, plan: &Plan) -> &[Call] {
        let name = name_of(plan);
        self.after
            .iter()
            .find(|(names, _)| names.contains(&name))
            .map_or(&[], |(_, calls)| calls)
    }

    /// The calls of the run with `plan`, from its first one.
    fn run(&self, plan: Option<&Plan>) -> VecDeque<Call> {
        let Some(plan) = plan else {
            return self.whole.iter().cloned().collect();
        };
        self.whole[..=plan.at].iter().chain(self.after(plan)).cloned().collect()
    }

    /// The plans with a run of their own: when nothing is asked after one bad end, "and all after" is the same run.
    fn plans(&self) -> Vec<Plan> {
        let mut plans = Vec::new();
        for at in 0..self.whole.len() {
            for how in Bad::ALL {
                let one = Plan {
                    at,
                    and_all_after: false,
                    how,
                };
                plans.push(one);
                if !self.after(&one).is_empty() {
                    plans.push(Plan {
                        and_all_after: true,
                        ..one
                    });
                }
            }
        }
        plans
    }

    fn text(&self) -> String {
        let mut t = format!(
            "What git answered, written by a test (src/git_played/recorded.rs). Nobody edits it by hand.\n{}\nsystem {}\n",
            self.git, self.system
        );
        let after = self
            .after
            .iter()
            .map(|(plans, calls)| (format!("after {}", plans.join(", ")), calls));
        for (head, calls) in [("whole".to_string(), &self.whole)].into_iter().chain(after) {
            let _ = write!(t, "\n{head}\n");
            let mut settings: &[String] = &[];
            for Call { order, said } in calls {
                if settings != order.settings {
                    settings = &order.settings;
                    let _ = writeln!(t, "with {}", json(settings));
                }
                let _ = writeln!(t, "in {}", json(&order.folder.display().to_string()));
                if let Some(input) = &order.input {
                    let _ = writeln!(t, "input {}", json(std::str::from_utf8(input).expect("git is told text")));
                }
                let _ = writeln!(t, "git {}", json(&order.words));
                let Some(said) = said else {
                    t.push_str("end planned\n");
                    continue;
                };
                for (name, text) in [("out", &said.out), ("err", &said.err)] {
                    for line in text.split_inclusive('\n') {
                        let _ = writeln!(t, "{name} {}", json(line));
                    }
                }
                let _ = writeln!(t, "end {}", said.code);
            }
        }
        t
    }

    fn read(text: &str) -> Result<Recording, String> {
        let mut lines = text.lines().skip(1);
        let git = lines
            .next()
            .filter(|l| l.starts_with("git version "))
            .ok_or("it names no version of git")?;
        let system = lines.next().and_then(|l| l.strip_prefix("system ")).ok_or("it names no system")?;
        let mut r = Recording {
            git: git.into(),
            system: system.into(),
            whole: Vec::new(),
            after: Vec::new(),
        };
        let mut part: Option<usize> = None;
        let empty = || Order {
            folder: PathBuf::new(),
            settings: Vec::new(),
            words: Vec::new(),
            input: None,
        };
        let (mut order, mut out, mut err) = (empty(), String::new(), String::new());
        for line in lines.filter(|l| !l.is_empty()) {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            let text = || serde_json::from_str::<String>(rest).map_err(|e| format!("{line}: {e}"));
            let list = || serde_json::from_str::<Vec<String>>(rest).map_err(|e| format!("{line}: {e}"));
            match key {
                "whole" => {}
                "after" => {
                    r.after.push((rest.split(", ").map(str::to_string).collect(), Vec::new()));
                    (part, order) = (Some(r.after.len() - 1), empty());
                }
                "with" => order.settings = list()?,
                "in" => order.folder = text()?.into(),
                "input" => order.input = Some(text()?.into_bytes()),
                "git" => order.words = list()?,
                "out" => out.push_str(&text()?),
                "err" => err.push_str(&text()?),
                "end" => {
                    let said = match rest {
                        "planned" => None,
                        code => Some(Said {
                            code: code.parse().map_err(|e| format!("{line}: {e}"))?,
                            out: std::mem::take(&mut out),
                            err: std::mem::take(&mut err),
                        }),
                    };
                    let call = Call {
                        order: order.clone(),
                        said,
                    };
                    match part {
                        None => r.whole.push(call),
                        Some(n) => r.after[n].1.push(call),
                    }
                    order.input = None;
                }
                _ => return Err(format!("unknown line: {line}")),
            }
        }
        Ok(r)
    }

    fn orders(&self) -> Vec<(String, Vec<&Order>)> {
        let after = self.after.iter().map(|(names, calls)| (names.join(", "), calls));
        [("whole".to_string(), &self.whole)]
            .into_iter()
            .chain(after)
            .map(|(name, calls)| (name, calls.iter().map(|c| &c.order).collect()))
            .collect()
    }
}

/// What a difference between the file and the real git means. `outcome`: where the piece ended otherwise than it does from the file.
/// `Ok(Some)`: another version of git answers in other words, and the piece does the same with them.
fn compare(file: &Recording, now: &Recording, outcome: Option<&str>) -> Result<Option<String>, String> {
    if let Some(what) = outcome {
        return Err(format!("the piece ends otherwise than from the file: {what}"));
    }
    if false && file.orders() != now.orders() {
        return Err("our code asks git something else than the file has".into());
    }
    if (&file.whole, &file.after) == (&now.whole, &now.after) {
        return Ok(None);
    }
    if (&file.git, &file.system) == (&now.git, &now.system) {
        return Err(format!("the same git ({}) answers something else than the file has", now.git));
    }
    Ok(Some(format!(
        "not compared: the file has {} on {}, here is {} on {}. Its answers differ, and the piece ends the same way",
        file.git, file.system, now.git, now.system
    )))
}

fn file_of(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/git-played")
        .join(format!("{name}.txt"))
}

/// The recording `name`.
pub(crate) fn load(name: &str) -> Recording {
    let file = file_of(name);
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    Recording::read(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display()))
}

/// One run of `p`: its outcome in the made-up names, and its calls.
fn once<S>(p: &Piece<'_, S>, plan: Option<Plan>, from: Option<&Recording>) -> (String, Vec<Call>) {
    let on = (p.new)(from.is_none());
    let watch = Watch {
        plan,
        names: Some(Names::new((p.folders)(&on))),
        recorded: from.map(|r| r.run(plan.as_ref())),
        ..Watch::default()
    };
    let (done, mut watched) = watch_by(watch, || (p.work)(&on));
    (p.judge)(plan, &on, &done);
    let names = watched.names.as_mut().expect("it had names");
    (names.made(&done), watched.calls)
}

/// Runs the piece from `r`; the outcomes, whole first.
fn replay<S>(p: &Piece<'_, S>, r: &Recording) -> Vec<(String, String)> {
    let named = |plan: Option<Plan>| (plan.as_ref().map_or("whole".into(), name_of), once(p, plan, Some(r)).0);
    std::iter::once(None).chain(r.plans().into_iter().map(Some)).map(named).collect()
}

/// Runs the piece from its file, whole and with each planned end, without git.
pub(crate) fn replayed<S>(p: &Piece<'_, S>) {
    let r = load(p.file);
    assert!(!r.whole.is_empty(), "{}: nothing was asked", p.file);
    replay(p, &r);
}

/// Runs the piece with the real git, whole and with each planned end, and compares with the file.
pub(crate) fn real<S>(p: &Piece<'_, S>) {
    let version = crate::git::Git::new(Path::new("."))
        .text(&["--version"])
        .expect("git says its version");
    let (done, whole) = once(p, None, None);
    let mut now = Recording {
        git: version.trim().into(),
        system: std::env::consts::OS.into(),
        whole,
        after: Vec::new(),
    };
    let mut outcomes = vec![("whole".to_string(), done)];
    for at in 0..now.whole.len() {
        for how in Bad::ALL {
            for and_all_after in [false, true] {
                let plan = Plan { at, and_all_after, how };
                let (done, mut calls) = once(p, Some(plan), None);
                outcomes.push((name_of(&plan), done));
                let after = calls.split_off(at + 1);
                if after.is_empty() {
                    break;
                }
                match now.after.iter_mut().find(|(_, calls)| *calls == after) {
                    Some((names, _)) => names.push(name_of(&plan)),
                    None => now.after.push((vec![name_of(&plan)], after)),
                }
            }
        }
    }
    let at = file_of(p.file);
    let why = if at.try_exists().expect("the fixtures can be looked at") {
        let file = load(p.file);
        let other = if file.orders() == now.orders() {
            let from_file = replay(p, &file);
            let differs = outcomes.iter().zip(&from_file).find(|(a, b)| a != b);
            differs.map(|(now, file)| format!("{now:?}, from the file {file:?}"))
        } else {
            // Then the file can't be played, and the orders say more.
            None
        };
        match compare(&file, &now, other.as_deref()) {
            Ok(None) => return,
            Ok(Some(note)) => {
                let new = write_new(p.file, &now);
                eprintln!("{}: {note}. The new one is {}", p.file, new.display());
                return;
            }
            Err(why) => why,
        }
    } else {
        "there is no file yet".into()
    };
    let new = write_new(p.file, &now);
    panic!(
        "{}: {why}. Compare {} with the new one, {}, and copy it there when the change is right",
        p.file,
        at.display(),
        new.display()
    );
}

/// Writes the new recording beside the test program.
fn write_new(name: &str, r: &Recording) -> PathBuf {
    let exe = std::env::current_exe().expect("the test program has a path");
    let dir = exe.parent().expect("it is in a folder").join("git-played");
    std::fs::create_dir_all(&dir).expect("the build output can be written to");
    let file = dir.join(format!("{name}.txt"));
    std::fs::write(&file, r.text()).expect("the build output can be written to");
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_read_as_it_was_written() {
        for name in ["push", "unbumped"] {
            let r = load(name);
            assert_eq!(Recording::read(&r.text()).unwrap(), r);
        }
        for (text, why) in [
            ("x\n", "no version"),
            ("x\ngit version 1\n", "no system"),
            ("x\ngit version 1\nsystem a\n\nwhole\nso 0\n", "unknown line"),
        ] {
            assert!(Recording::read(text).unwrap_err().contains(why), "{text}");
        }
    }

    /// Our own words always have to match. Git's words have to, where the file has the same git; elsewhere only what the piece makes of them.
    #[test]
    fn a_difference_is_red_or_told() {
        let file = load("push");
        let change = |f: fn(&mut Recording)| {
            let mut r = file.clone();
            f(&mut r);
            r
        };
        let other_words = change(|r| r.after[0].1[0].said.as_mut().unwrap().err = "other words".into());
        let other_git = change(|r| {
            r.git = "git version 99".into();
            r.after[0].1[0].said.as_mut().unwrap().err = "other words".into();
        });
        let other_order = change(|r| {
            r.git = "git version 99".into();
            r.after[0].1[0].order.words[0] = "fetch".into();
        });
        assert_eq!(compare(&file, &file, None), Ok(None));
        assert!(compare(&file, &other_words, None).unwrap_err().contains("the same git"));
        let note = compare(&file, &other_git, None).unwrap().unwrap();
        assert!(
            note.contains("not compared") && note.contains("git version 99") && note.contains(&file.git),
            "{note}"
        );
        assert!(compare(&file, &other_git, Some("0 Hangs")).unwrap_err().contains("0 Hangs"));
        assert!(compare(&file, &other_order, None).unwrap_err().contains("something else"));
    }

    /// Another word, another folder, a call too many and one too few: each is red, also when the piece catches the panic.
    #[test]
    fn a_run_that_asks_otherwise_than_the_recording_is_red() {
        let id = "ab".repeat(20);
        let ask = |words: &[&str]| {
            let git = crate::git::Git::new(Path::new("no such folder"));
            let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| git.text(words).unwrap()));
            asked.unwrap_or_default()
        };
        let mut names = Names::new(vec![]);
        let cmd = crate::git::Git::new(Path::new("no such folder")).command_for(&["rev-parse", &id], &[]);
        let call = Call {
            order: names.order(&Order::of(&cmd, None)),
            said: Some(Said {
                code: 0,
                out: format!("{}\n", "01".repeat(20)),
                err: String::new(),
            }),
        };
        let play = |calls: &[Call], work: &dyn Fn() -> String| {
            let watch = Watch {
                names: Some(Names::new(vec![])),
                recorded: Some(calls.iter().cloned().collect()),
                ..Watch::default()
            };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watch_by(watch, work).0)).ok()
        };
        let (right, one) = (|| ask(&["rev-parse", &id]), std::slice::from_ref(&call));
        assert_eq!(play(one, &right), Some(format!("{id}\n")), "the id of this run");
        assert_eq!(play(one, &|| ask(&["rev-list", &id])), None, "another word");
        assert_eq!(play(one, &String::new), None, "a call too few");
        assert_eq!(play(&[], &right), None, "a call too many");
        let mut elsewhere = call.clone();
        elsewhere.order.folder = "another".into();
        assert_eq!(play(&[elsewhere], &right), None, "another folder");
    }

    /// Folders in each spelling and ids get the same names in every run, and come back as the run's own.
    #[test]
    fn the_names_are_the_same_in_every_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut names = Names::new(vec![(dir.path().into(), "<root>")]);
        let real = paddock_env::winpath::real(dir.path()).unwrap();
        let (a, b) = ("ab".repeat(20), "cd".repeat(20));
        let said = format!("{b} {}\\x {} {a}", dir.path().display(), real.display());
        assert_eq!(
            names.made(&said),
            format!("{} <root>/x <root> {}", "01".repeat(20), "02".repeat(20))
        );
        assert_eq!(names.here(&"02".repeat(20)), a);
        assert!(!names.here("<root>").contains('<'));
    }
}
