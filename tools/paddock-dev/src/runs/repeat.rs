// ci-runs-reader: takes the client's type of a run; it asks no server
//! What it takes to do a run again: the command, and the programs that each machine worked with. Pure.

use super::report::{Repeat, Tools};
use crate::ci_runs::client::RunInfo;
use crate::ci_runs::dispatch::{DispatchTag, RunKind};
use crate::shown::{Known, Shown, safe};
use paddock_run::mask::Secrets;
use std::collections::{BTreeMap, BTreeSet};

/// The tools of a job with their versions, or why they are not known.
pub type Versions = Result<BTreeMap<String, Result<String, String>>, String>;

/// How to do `run` again. `base` is the commit that it was compared with, when it says one, and `tools` are the machine and the versions of each
/// job that ran.
pub(super) fn of(run: &RunInfo, base: Result<Option<&str>, &str>, tools: Result<Vec<(&str, Versions)>, &str>, secrets: &Secrets) -> Repeat {
    Repeat {
        command: command(run, base).map(|c| safe(secrets, &c)).map_err(|why| safe(secrets, &why)),
        tools: tools.map(|t| machines(t, secrets)).map_err(|why| safe(secrets, why)),
    }
}

/// The command that starts the same work on the branch as it is then.
fn command(run: &RunInfo, base: Result<Option<&str>, &str>) -> Result<String, String> {
    let Some(tag) = DispatchTag::of_title(&run.title) else {
        return Err(match run.event.as_str() {
            "schedule" => "it was started by the clock, not by a command".into(),
            "push" => "it was started by a push, not by a command".into(),
            _ => "it does not say with which inputs it was started".into(),
        });
    };
    let input = match tag.kind {
        RunKind::Full => String::new(),
        RunKind::Since(red) => format!(" --input since_run={red}"),
        RunKind::Member => match base {
            Ok(Some(base)) => format!(" --input base={}", plain(base)?),
            Ok(None) => return Err("it does not say with which commit it was compared".into()),
            Err(why) => return Err(why.into()),
        },
        RunKind::Part => return Err("it ran one part only, and does not say which".into()),
    };
    let file = run.workflow().rsplit('/').next().unwrap_or_default();
    Ok(format!(
        "./dev ci dispatch {} --ref {}{input} --max 2h",
        plain(file)?,
        plain(&run.head_branch)?
    ))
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

    fn run(title: &str, branch: &str) -> RunInfo {
        RunInfo {
            title: title.into(),
            path: format!(".gitea/workflows/ci.yml@refs/heads/{branch}"),
            event: "workflow_dispatch".into(),
            head_branch: branch.into(),
            ..RunInfo::default()
        }
    }

    #[test]
    fn a_dispatched_run_has_the_command_with_its_inputs() {
        let of = |kind: &str| command(&run(&format!("ci [dispatch 1a2b3c4d5e6f7a8b.{kind}]"), "feat/a"), Ok(Some("ab12")));
        let line = |input: &str| Ok(format!("./dev ci dispatch ci.yml --ref feat/a{input} --max 2h"));
        assert_eq!(of("full"), line(""));
        assert_eq!(of("full.landing"), line(""), "only a landing makes a landing");
        assert_eq!(of("since-13"), line(" --input since_run=13"));
        assert_eq!(of("member"), line(" --input base=ab12"));
        assert_eq!(of("part"), Err("it ran one part only, and does not say which".into()));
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
            assert!(command(&run, Ok(None)).unwrap_err().contains(says), "{event}");
        }
    }

    #[test]
    fn a_name_that_a_shell_would_read_as_more_gives_no_command() {
        for branch in ["a;rm", "a$(id)", "a`id`", "a'b", "a b", "a&b", "a|b", "-a", ""] {
            let title = "ci [dispatch 1a2b3c4d5e6f7a8b.full]";
            assert!(command(&run(title, branch), Ok(None)).is_err(), "{branch}");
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
