// ci-runs-reader: takes the client's type of a run; it asks no server
//! What it takes to do a run again: the command, and the programs that each machine worked with. Pure.

use super::report::{Asked, Repeat, Tools};
use crate::ci_runs::client::RunInfo;
use crate::ci_runs::dispatch::{DispatchTag, RunKind};
use crate::ci_runs::role::{self, Role};
use crate::shown::{Known, Shown, safe};
use crate::trailers;
use paddock_run::mask::Secrets;
use std::collections::{BTreeMap, BTreeSet};

/// The tools of a job with their versions, or why they are not known.
pub type Versions = Result<BTreeMap<String, Result<String, String>>, String>;

/// The message of the commit that a run tested; `Ok(None)` when the server has no such commit.
type Message<'a> = Result<Option<&'a str>, &'a str>;

/// How to do `run` again. `red` says whether a job failed that counts, and `tools` are the machine and the versions of each job that ran.
pub(super) fn of(
    run: &RunInfo,
    red: Result<bool, &str>,
    message: Message<'_>,
    tools: Result<Vec<(&str, Versions)>, &str>,
    secrets: &Secrets,
) -> Repeat {
    Repeat {
        command: command(run, red, message)
            .map(|c| safe(secrets, &c))
            .map_err(|why| safe(secrets, &why)),
        tools: tools.map(|t| machines(t, secrets)).map_err(|why| safe(secrets, why)),
    }
}

/// Which part of the work the run was started for, as far as its title says.
pub(super) fn asked(run: &RunInfo) -> Asked {
    match DispatchTag::of_title(&run.title).map(|tag| tag.kind) {
        // A trial is compared with a commit, and does all that this comparison finds.
        None | Some(RunKind::Full | RunKind::Member) => Asked::Whole,
        Some(RunKind::Since(first)) => Asked::FailedOf(first),
        Some(RunKind::Part) => Asked::Part,
    }
}

/// Whether nothing narrowed the run, as far as its title says: a run that a command narrowed names no commit in its plan, though it had one.
pub(super) fn ran_whole(run: &RunInfo) -> bool {
    DispatchTag::of_title(&run.title).is_none_or(|tag| tag.kind == RunKind::Full)
}

/// The command that does the same work on the branch as it is then. It has to be one that `./dev` takes: otherwise the reason why there is none.
fn command(run: &RunInfo, red: Result<bool, &str>, message: Message<'_>) -> Result<String, String> {
    let Some(tag) = DispatchTag::of_title(&run.title) else {
        return Err(match run.event.as_str() {
            "schedule" => "it was started by the clock, not by a command".into(),
            "push" => "it was started by a push, not by a command".into(),
            _ => "it does not say with which inputs it was started".into(),
        });
    };
    let file = plain(run.workflow().rsplit('/').next().unwrap_or_default())?;
    if file != "ci.yml" {
        return Err(format!(
            "it was a run of {file}, and nothing keeps the inputs that it was started with"
        ));
    }
    let branch = plain(&run.head_branch)?;
    let role = role::of_run(run);
    let of_trial = branch.strip_prefix("trial/").filter(|_| role == Role::Trial);
    let own = of_trial.unwrap_or(branch);
    if trailers::is_measurement(own) {
        return Err("it ran a branch that is only for a measurement: ./dev ci dispatch takes none, ./dev ci run-test does".into());
    }
    if of_trial.is_some() {
        // It merges the newest main itself, and after a red trial it runs only what failed.
        let apps = switched_on(message)?;
        return Ok(format!("./dev ci dispatch {file} --trial {own} --onto origin/main{apps} --max 2h"));
    }
    if role == Role::Landing {
        return Ok(format!("./dev land {own}"));
    }
    let input = match tag.kind {
        // The dispatcher refuses another full run before one of the failed jobs alone is green.
        RunKind::Full if red? => format!(" --input since_run={}", run.id),
        RunKind::Full => String::new(),
        RunKind::Since(first) => format!(" --input since_run={first}"),
        RunKind::Member => return Err("it was compared with a commit that it does not name".into()),
        RunKind::Part => return Err("it ran one part only, and does not say which".into()),
    };
    Ok(format!("./dev ci dispatch {file} --ref {own}{input} --max 2h"))
}

/// The option for the apps that a trial switched on, which only its commit names. A command without them would quietly test less.
fn switched_on(message: Message<'_>) -> Result<String, String> {
    let unknown = |why: &str| format!("which apps the trial switched on is not known: {why}");
    let message = message.map_err(unknown)?.ok_or_else(|| unknown("the server has no such commit"))?;
    let apps = trailers::trial_activated(message);
    for app in &apps {
        plain(app)?;
    }
    Ok(match apps.is_empty() {
        true => String::new(),
        false => format!(" --activate {}", apps.join(",")),
    })
}

/// `word` as it may stand in a line that somebody pastes into a shell: a name with other characters could be a command of its own.
fn plain(word: &str) -> Result<&str, String> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "._/@-".contains(c);
    match word {
        "" => Err("it does not name its branch or its file".into()),
        w if w.starts_with('-') || !w.chars().all(ok) => Err(format!("the name {w:?} can't stand in a command as it is")),
        w => Ok(w),
    }
}

/// What the jobs of a machine named, and why others named nothing.
#[derive(Default)]
struct Named {
    versions: BTreeSet<(String, Result<String, String>)>,
    not: BTreeSet<String>,
}

/// The versions by machine. Two jobs of one machine may differ, and then both stand here.
fn machines(jobs: Vec<(&str, Versions)>, secrets: &Secrets) -> Vec<Tools> {
    let mut all: BTreeMap<&str, Named> = BTreeMap::new();
    for (machine, versions) in jobs {
        let named = all.entry(machine).or_default();
        match versions {
            Ok(versions) => named.versions.extend(versions),
            Err(why) => drop(named.not.insert(why)),
        }
    }
    let shown = |text: &str| safe(secrets, text);
    let of = |(machine, named): (&str, Named)| {
        // What one job could not say matters only where no other job of the machine said it.
        let not = named.not.iter().filter(|_| named.versions.is_empty());
        let not = not.map(|why| (Shown::from("its programs"), Err(shown(why))));
        let version = |v: &Result<String, String>| -> Known<Shown> { v.as_ref().map(|v| shown(v)).map_err(|why| shown(why)) };
        Tools {
            machine: shown(machine),
            versions: named
                .versions
                .iter()
                .map(|(name, v)| (shown(name), version(v)))
                .chain(not)
                .collect(),
        }
    };
    all.into_iter().map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_runs::dispatch::new_dispatch_id;

    fn run(title: &str, branch: &str) -> RunInfo {
        RunInfo {
            title: title.into(),
            path: format!("ci.yml@refs/heads/{branch}"),
            event: "workflow_dispatch".into(),
            head_branch: branch.into(),
            ..RunInfo::default()
        }
    }

    /// The title that the dispatcher gives a run of this kind; `true` for a landing's.
    fn title((kind, landing): &(RunKind, bool)) -> String {
        format!("ci.yml [dispatch {}]", new_dispatch_id(kind, *landing))
    }

    #[test]
    fn a_title_says_for_which_part_of_the_work_the_run_was_started() {
        let of = |kind| asked(&run(&title(&(kind, false)), "feat/a"));
        assert_eq!(of(RunKind::Since(13)), Asked::FailedOf(13));
        assert_eq!([of(RunKind::Full), of(RunKind::Member)], [Asked::Whole; 2]);
        assert_eq!(of(RunKind::Part), Asked::Part);
        assert_eq!(asked(&run("a title of the server", "main")), Asked::Whole);
    }

    /// 33 of the recorded runs say `member`, and all of these are trials.
    #[test]
    fn a_dispatched_run_has_a_command_that_is_not_refused() {
        let of = |kind: &(RunKind, bool), branch: &str, red| {
            let run = RunInfo {
                id: 14,
                ..run(&title(kind), branch)
            };
            command(&run, red, Ok(Some("Merge feat/a")))
        };
        let (full, member, since) = ((RunKind::Full, false), (RunKind::Member, false), (RunKind::Since(13), false));
        let line = |input: &str| Ok(format!("./dev ci dispatch ci.yml --ref feat/a{input} --max 2h"));
        let trial = Ok("./dev ci dispatch ci.yml --trial feat/a --onto origin/main --max 2h".to_string());
        assert_eq!(of(&full, "feat/a", Ok(false)), line(""));
        assert_eq!(of(&full, "feat/a", Ok(true)), line(" --input since_run=14"));
        assert_eq!(of(&full, "feat/a", Err("no answer")), Err("no answer".into()));
        assert_eq!(of(&since, "feat/a", Ok(true)), line(" --input since_run=13"));
        for kind in [&member, &since, &full] {
            assert_eq!(of(kind, "trial/feat/a", Ok(true)), trial, "{kind:?}");
        }
        assert_eq!(of(&(RunKind::Full, true), "feat/a", Ok(true)), Ok("./dev land feat/a".into()));
        for (kind, branch, says) in [
            (&(RunKind::Part, false), "feat/a", "one part only"),
            (&member, "feat/a", "does not name"),
            (&full, "measure/a", "only for a measurement"),
            (&member, "trial/measure/a", "only for a measurement"),
        ] {
            let why = of(kind, branch, Ok(false)).unwrap_err();
            assert!(why.contains(says), "{branch}: {why}");
        }
        let release = RunInfo {
            path: "dyno-release.yml@refs/heads/feat/a".into(),
            ..run(&title(&full), "feat/a")
        };
        let why = command(&release, Ok(false), Ok(None)).unwrap_err();
        assert!(why.contains("dyno-release.yml") && why.contains("inputs"), "{why}");
    }

    #[test]
    fn a_trials_command_switches_on_the_same_apps_or_there_is_none() {
        let trial = run(&title(&(RunKind::Member, false)), "trial/feat/a");
        let of = |message: Message<'_>| command(&trial, Ok(true), message);
        let apps = |apps: &str| format!("Merge feat/a\n\n{}: {apps}", trailers::TRIAL_ACTIVATE);
        let line = "./dev ci dispatch ci.yml --trial feat/a --onto origin/main --activate debrief,dyno --max 2h";
        assert_eq!(of(Ok(Some(&apps("debrief,dyno")))), Ok(line.into()));
        for (message, says) in [
            (Err("no answer"), "is not known: no answer"),
            (Ok(None), "has no such commit"),
            (Ok(Some(apps("a;rm").as_str())), "can't stand in a command"),
        ] {
            let why = of(message).unwrap_err();
            assert!(why.contains(says), "{why}");
        }
    }

    #[test]
    fn a_run_that_no_command_started_says_so() {
        for (event, says) in [
            ("schedule", "by the clock"),
            ("push", "by a push"),
            ("workflow_dispatch", "with which inputs"),
        ] {
            let run = RunInfo {
                event: event.into(),
                ..run("a commit", "main")
            };
            assert!(command(&run, Ok(false), Ok(None)).unwrap_err().contains(says), "{event}");
        }
    }

    #[test]
    fn a_name_that_a_shell_would_read_as_more_gives_no_command() {
        for branch in ["a;rm", "a$(id)", "a`id`", "a'b", "a b", "a&b", "a|b", "-a", ""] {
            let title = title(&(RunKind::Full, false));
            assert!(command(&run(&title, branch), Ok(false), Ok(None)).is_err(), "{branch}");
        }
    }

    #[test]
    fn a_machine_has_every_version_that_its_jobs_named() {
        let of = |v: &[(&str, &str)]| Ok(v.iter().map(|(n, v)| ((*n).to_string(), Ok((*v).to_string()))).collect());
        let jobs = vec![
            ("mac", of(&[("node", "24.1"), ("rustc", "1.100")])),
            ("linux", Err("the job kept no versions of its tools".into())),
            ("mac", of(&[("node", "24.2"), ("rustc", "1.100")])),
            ("mac", Err("cut off".into())),
        ];
        let all = machines(jobs, &Secrets::default());
        let line = |t: &Tools| {
            let one = |(n, v): &(Shown, Known<Shown>)| format!("{n} {}", v.as_ref().map_or_else(|w| format!("({w})"), Shown::to_string));
            format!("{}: {}", t.machine, t.versions.iter().map(one).collect::<Vec<_>>().join(", "))
        };
        let lines: Vec<String> = all.iter().map(line).collect();
        assert_eq!(
            lines,
            [
                "linux: its programs (the job kept no versions of its tools)",
                "mac: node 24.1, node 24.2, rustc 1.100"
            ]
        );
    }
}
