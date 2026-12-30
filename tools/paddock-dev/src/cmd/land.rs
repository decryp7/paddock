use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use crate::land::events::Events;
use crate::land::{self, Ended, StopKind};
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 245;

/// Land green branches on main, one by one in the order given, each merging the newest main (user decision 758): fetch; merge main
/// into a branch that lacks it (merge check, push check with main's tool binary and its self-check rows with the merged tree's own tool,
/// a fast-forward push of the branch); rule 54 and landing-held with the merged tree's own tool (decision 766 a); reuse the green
/// landing verdict of the exact head or dispatch ONE full ci.yml run and wait on it (an infrastructure fault is rerun once, any other
/// red stops); rule 54 once with the gates landing-held will hold; landing-held; a fast-forward push of main confirmed with ls-remote;
/// the counting run's fix items; the landed worktrees dropped; the remote refs left listed for your delete script. It never forces,
/// never deletes a ref and stops at the first red, refusal or step it cannot measure, touching nothing more; a branch that conflicts
/// with main is skipped (the landing worktree left clean) and the queue goes on (decision 772 b). Every step writes start and end
/// events (UTC, one id) to `<git common dir>/paddock-pre-push/land/<run id>/events.clef` beside each step's log. Exit 0 all landed (or
/// planned), 4 some skipped and nothing red, 5 red or refused, 6 not measured. A landing never waits for the nightly (decision 926 of
/// 2026-12-23).
/// Needs GITEA_TOKEN (write scope) in the environment.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The branches on origin, landed in this order. `BRANCH@SHA` names the head the branch was cleared at (7 to 40 hex digits): just
    /// before it starts, origin is fetched and the branch must still be at that head, else the queue stops there with nothing of it
    /// started (decision 846 of 2026-12-21). Where the repository has a roadmap (`./dev roadmap`), the head comes from the branch's
    /// entry: another one named here is refused, and so is a branch whose entry is not cleared.
    #[arg(required = true, value_name = "BRANCH[@SHA]")]
    branches: Vec<String>,
    /// The bound of each long step (a wait on a run, a dispatch waiting for a busy runner, rule 54, a push whose hook runs the due rows),
    /// for example 3h. Every wait ends.
    #[arg(long, value_name = "DURATION", default_value = "3h")]
    max: String,
    /// Print what each branch would take (merge or not, a reused verdict or a dispatch) and change nothing on origin or in any
    /// worktree (it fetches and keeps its step logs).
    #[arg(long)]
    dry_run: bool,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = crate::ci_runs::SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// A branch name `./dev land` takes: not main, no option, no range or odd character (git's own rules are checked when it is read).
fn check_branch(b: &str) -> Result<(), CliError> {
    if let Some(why) = crate::trailers::measurement_refusal(b) {
        return Err(CliError::usage(why));
    }
    let bad = b.is_empty()
        || b == "main"
        || b.starts_with(['-', '+', '/'])
        || b.ends_with('/')
        || b.contains("..")
        || b.chars().any(|c| c.is_whitespace() || "~^:?*[\\".contains(c));
    if bad {
        return Err(CliError::usage(format!("{b:?} is not a branch `./dev land` lands."))
            .with_hint("Name branches on origin, other than main, for example `./dev land fix/x`."));
    }
    Ok(())
}

/// `BRANCH[@SHA]` as the branch and the head it was cleared at. A suffix after the last `@` counts as a head only when it is 7 to 40 hex
/// digits; anything else stays part of the branch name (git allows `@` in one).
pub(crate) fn split_cleared(arg: &str) -> (String, Option<String>) {
    match arg.rsplit_once('@') {
        Some((b, sha)) if !b.is_empty() && (7..=40).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit()) => {
            (b.to_string(), Some(sha.to_ascii_lowercase()))
        }
        _ => (arg.to_string(), None),
    }
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let parsed: Vec<(String, Option<String>)> = a.branches.iter().map(|b| split_cleared(b)).collect();
    let branches: Vec<String> = parsed.iter().map(|(b, _)| b.clone()).collect();
    let a = &Args {
        branches,
        max: a.max.clone(),
        dry_run: a.dry_run,
        repo: a.repo.clone(),
        server: a.server.clone(),
    };
    for b in &a.branches {
        check_branch(b)?;
    }
    let mut seen = std::collections::BTreeSet::new();
    if let Some(dup) = a.branches.iter().find(|b| !seen.insert(b.as_str())) {
        return Err(CliError::usage(format!("{dup} is named twice.")).with_hint("Name each branch once, in the order to land."));
    }
    let max = crate::wait::parse_duration(&a.max).map_err(CliError::usage)?;
    if max.is_zero() || max > crate::wait::MAX_LIMIT {
        return Err(CliError::usage(format!("--max {} is out of range: use 1s to 24h.", a.max)));
    }
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("the current folder cannot be read: {e}")))?;
    let root = crate::ci_runs::find_root(&cwd)
        .ok_or_else(|| CliError::usage("not inside a checkout of the repository.").with_hint("Run it in a worktree of paddock."))?;
    let roadmap = Here::for_landing(&root);
    let (cleared, unlisted) = cleared_heads(&parsed, roadmap.as_ref())?;
    if !a.dry_run {
        crate::ci_runs::token_that_can(
            crate::process_env::var("GITEA_TOKEN"),
            "write: `./dev land` dispatches, reruns and pushes",
        )?;
    }
    let tool = crate::tool_cache::self_exe().map_err(|e| CliError::failure(format!("this tool cannot name its own binary: {e}")))?;
    let now_us = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
    };
    let stamp = paddock_run::timefmt::rfc3339_micros(now_us());
    let id = format!(
        "land-{}-{}",
        stamp.chars().filter(char::is_ascii_digit).take(14).collect::<String>(),
        std::process::id()
    );
    let folder = land::real::run_folder(&root, &id);
    if !a.dry_run {
        land::real::claim_and_prune(&folder);
    }
    let mut ev = Events::new(
        id.clone(),
        Box::new(now_us),
        (!a.dry_run).then(|| folder.join("events.clef")),
        Box::new(|l: &str| eprintln!("{l}")),
    )
    .with_records(land::records::file_of(&root));
    ev.note(&format!(
        "run {id} from {} with {} (max {} per long step); logs in {}",
        root.display(),
        tool.display(),
        crate::wait::fmt_duration(max),
        folder.display()
    ));
    // Held from the first step to the return (a crash or a signal frees it too): a dispatch of a trial or a stress run asks it, so it waits
    // for this landing before this landing's own CI run exists (`crate::land_hold`). A dry run changes nothing and holds nothing.
    let hold = landing_hold(crate::land_hold::take_retrying(&root, &a.branches, a.dry_run), &mut |l| ev.note(l))?;
    unlisted.iter().for_each(|l| ev.note(l));
    let front = std::env::home_dir().map(|home| paddock_run::front::in_home(&home));
    let mut ports = land::real::Real::new(root, max, folder.clone(), (a.server.clone(), a.repo.clone()), tool, front);
    let ended = land::land_queue_cleared(&mut ports, &mut ev, &a.branches, &cleared, a.dry_run);
    // This landing is over: the roadmap's question "does a landing run?" must not see it.
    drop(hold);
    let mut after = Vec::new();
    if let Some(here) = roadmap.filter(|_| !a.dry_run) {
        after = here.after_land(&ended).unwrap_or_else(|e| {
            vec![format!(
                "::warning::roadmap: the landing is over, but the roadmap was not written: {}",
                e.text()
            )]
        });
    }
    // One line of the machine's health (decision 805): read-only, it prunes nothing and never changes the exit.
    let s = crate::env_health::setup(paddock_env::vars().collect(), &cwd, None);
    after.push(crate::env_health::summary_line(&crate::env_health::check_here(
        &s, false, false, None,
    )));
    Ok(report(&ended, &a.branches, &id, &folder, after))
}

/// The heads the branches land at (a branch and its cleared commit) and a line for each branch without an entry: the roadmap's cleared
/// commit where the repository has a roadmap, else the one named by hand.
type Heads = (Vec<(String, String)>, Vec<String>);

fn cleared_heads(parsed: &[(String, Option<String>)], roadmap: Option<&Here>) -> Result<Heads, CliError> {
    let seen = roadmap.and_then(|here| match here.store.read() {
        Ok(seen) => Some(seen),
        Err(e) => {
            eprintln!("::warning::roadmap: the landing goes on without it: {e}");
            None
        }
    });
    if let Some(broken) = seen.as_ref().and_then(|s| s.broken.as_ref()) {
        eprintln!(
            "::warning::roadmap: {broken} The landing goes on: a cleared commit of the last good version counts, and nothing is refused."
        );
    }
    let mut heads = Vec::new();
    let mut lines = Vec::new();
    for (branch, given) in parsed {
        let head = match &seen {
            Some(seen) => match (crate::roadmap::cleared_head(&seen.roadmap, branch, given.as_deref()), &seen.broken) {
                (Ok((head, line)), _) => {
                    lines.extend(line);
                    head
                }
                // What an older version says must not stop a landing.
                (Err(r), Some(_)) => {
                    lines.push(format!("{branch} lands as named; the last good roadmap said: {}", r.why));
                    given.clone()
                }
                (Err(r), None) => return Err(crate::roadmap::refused(r)),
            },
            None => given.clone(),
        };
        heads.extend(head.map(|h| (branch.clone(), h)));
    }
    Ok((heads, lines))
}

/// What the landing lock's answer means for this run: the hold to keep (none for a dry run, or when the lock cannot be taken, which is
/// said), or a refusal when another landing holds it (one landing at a time on a machine, ER-24).
fn landing_hold(taken: crate::land_hold::Taken, note: &mut dyn FnMut(&str)) -> Result<Option<crate::land_hold::Hold>, CliError> {
    use crate::land_hold::Taken;
    match taken {
        Taken::Held(h) => {
            note("holding the landing lock: trials and stress runs wait for this landing");
            Ok(Some(h))
        }
        Taken::DryRun => Ok(None),
        Taken::Other(who) => Err(CliError::failure(format!(
            "another `./dev land` is running on this machine ({who}); one landing at a time."
        ))
        .with_hint("Wait for it to end (`./dev land` prints its run folder), then run this again; nothing was started.")),
        Taken::Unavailable(why) => {
            note(&format!(
                "::warning::the landing lock could not be taken ({why}); a dispatch will not see this landing before its CI run exists"
            ));
            Ok(None)
        }
    }
}

/// The answer: one block per branch, the ones not started, the lines `after` the landing, and the exit. What a landing warned of is said once
/// more at the very end, where a person looks.
fn report(ended: &[Ended], asked: &[String], id: &str, folder: &std::path::Path, after: Vec<String>) -> Report {
    let mut text = Vec::new();
    let mut warnings = Vec::new();
    let mut exit = Exit::Ok;
    let mut data = Vec::new();
    let mut skipped = Vec::new();
    for e in ended {
        match e {
            Ended::Landed {
                branch,
                sha,
                run,
                merged,
                notes,
                leftovers,
                onto: _,
            } => {
                text.push(format!(
                    "{branch}: landed {sha} on main (counting run {run}{})",
                    if *merged { ", main merged in" } else { "" }
                ));
                text.extend(notes.iter().map(|n| format!("  {n}")));
                warnings.extend(notes.iter().filter(|n| n.starts_with("::warning::")).cloned());
                if !leftovers.is_empty() {
                    text.push("  remote refs left for your delete script (nothing was deleted):".into());
                    text.extend(leftovers.iter().map(|r| format!("    {r}")));
                }
                data.push(serde_json::json!({"branch": branch, "landed": sha, "run": run, "merged": merged, "notes": notes, "leftovers": leftovers}));
            }
            Ended::Stopped {
                branch,
                step,
                kind,
                why,
                next,
            } => {
                text.push(format!(
                    "::error::{branch}: stopped at {step} ({}): {why}. Next step: {next}",
                    kind.word()
                ));
                exit = match kind {
                    StopKind::NotMeasured => Exit::NotMeasured,
                    // A skip is its own `Ended`; a stop never carries the kind (kept for completeness).
                    StopKind::Red | StopKind::Refused | StopKind::Skipped => Exit::Findings,
                };
                data.push(serde_json::json!({"branch": branch, "stopped": step.name(), "kind": kind.word(), "why": why, "next": next}));
            }
            Ended::Skipped { branch, step, why, next } => {
                text.push(format!("::warning::{branch}: skipped at {step}: {why}"));
                skipped.push(format!("  {branch}: {next}"));
                data.push(serde_json::json!({"branch": branch, "skipped": step.name(), "why": why, "next": next}));
            }
            Ended::AlreadyLanded { branch, sha } => {
                text.push(format!("{branch}: already in main at {sha}: nothing to land"));
                data.push(serde_json::json!({"branch": branch, "alreadyLanded": sha}));
            }
            Ended::Planned { branch, lines } => {
                text.push(format!("{branch} (dry run):"));
                text.extend(lines.iter().map(|l| format!("  {l}")));
                data.push(serde_json::json!({"branch": branch, "plan": lines}));
            }
        }
    }
    if !skipped.is_empty() {
        text.push(format!("skipped ({}), each with its next step:", skipped.len()));
        text.extend(skipped.iter().cloned());
        // A red or a not-measured stop says more; "some skipped" is its own code only when nothing else went wrong.
        if exit == Exit::Ok {
            exit = Exit::Refused;
        }
    }
    let not_started: Vec<&String> = asked.iter().skip(ended.len()).collect();
    if !not_started.is_empty() {
        text.push(format!(
            "not started: {}",
            not_started.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    text.push(format!("run {id}: events and step logs in {}", folder.display()));
    text.extend(after);
    text.extend(warnings);
    Report::new(
        serde_json::json!({"run": id, "branches": data, "notStarted": not_started, "folder": folder.display().to_string()}),
        text.join("\n"),
    )
    .with_exit(exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second `./dev land` is refused with the holder named; a free lock is held, a dry run holds nothing, and an unavailable lock is said
    /// and the landing goes on.
    #[test]
    fn a_second_land_is_refused_and_the_other_answers_are_kept_apart() {
        use crate::land_hold::{Taken, take_at};
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("land.lock");
        let mut said = Vec::new();
        let held = landing_hold(take_at(&path, &["fix/a".to_string()], false), &mut |l| said.push(l.to_string()));
        let hold = held.expect("the first landing is let in").expect("and holds the lock");
        assert!(said.iter().any(|l| l.contains("holding the landing lock")), "{said:?}");
        let second = landing_hold(take_at(&path, &["fix/b".to_string()], false), &mut |_| ());
        let Err(e) = second else { panic!("a second landing was let in") };
        assert!(
            e.to_string().contains("fix/a") && e.to_string().contains("one landing at a time"),
            "{e}"
        );
        drop(hold);
        assert!(
            landing_hold(take_at(&path, &[], true), &mut |_| ()).unwrap().is_none(),
            "a dry run holds nothing"
        );
        let mut said = Vec::new();
        assert!(
            landing_hold(Taken::Unavailable("no locks".into()), &mut |l| said.push(l.to_string()))
                .unwrap()
                .is_none()
        );
        assert!(said[0].contains("::warning::") && said[0].contains("no locks"), "{said:?}");
    }

    #[test]
    fn main_options_forcing_prefixes_ranges_and_odd_names_are_refused_as_branches() {
        // A leading `+` would make a forcing refspec of it.
        for bad in ["main", "-f", "--force", "+x", "a..b", "a b", "x:main", "/x", "x/", ""] {
            assert!(check_branch(bad).is_err(), "{bad:?} accepted");
        }
        for good in ["fix/x", "ci/one-command-land", "feat/a_b-2"] {
            assert!(check_branch(good).is_ok(), "{good}");
        }
    }

    /// Decision 939: a measurement branch was pushed with the quick checks only, so `land` refuses it and says why.
    #[test]
    fn a_measurement_branch_is_refused_with_its_reason() {
        for bad in ["measure/x", "origin/measure/x", "refs/heads/measure/x", "sync/measure/x/abc1234"] {
            let e = check_branch(bad).unwrap_err();
            assert!(
                e.message.contains("is a measurement branch") && e.message.contains("never lands"),
                "{bad}: {}",
                e.message
            );
        }
        for good in ["feat/measure", "fix/measure/x", "measured/x"] {
            assert!(check_branch(good).is_ok(), "{good}");
        }
    }

    fn roadmap(state: devkit_roadmap::State, head: Option<&str>) -> devkit_roadmap::Roadmap {
        let day: devkit_roadmap::Datetime = "2026-03-02".parse().unwrap();
        let mut e = devkit_roadmap::Entry::new(7, "x", state, day);
        e.branch = vec!["fix/x".into()];
        e.cleared = head.map(|h| devkit_roadmap::Cleared {
            head: h.into(),
            review: "r.md".into(),
            at: day,
        });
        devkit_roadmap::Roadmap::new(vec![e], vec![])
    }

    /// The commit comes from the entry; the same commit named by hand is fine at any length, another one is refused, and so is a branch
    /// that is not cleared, whatever is named by hand.
    #[test]
    fn a_landing_takes_the_cleared_commit_from_the_entry() {
        use crate::roadmap::cleared_head;
        use devkit_roadmap::State;
        let map = roadmap(State::Landing, Some("98ecb7f4f8"));
        for given in [None, Some("98ecb7f"), Some("98ecb7f4f8aaaaaaaaaa")] {
            assert_eq!(
                cleared_head(&map, "fix/x", given),
                Ok((Some("98ecb7f4f8".into()), None)),
                "{given:?}"
            );
        }
        let no = cleared_head(&map, "fix/x", Some("1234567")).unwrap_err();
        assert!(no.why.contains("entry 7 says 98ecb7f4f8"), "{no}");
        let map = roadmap(State::Review, None);
        for given in [None, Some("1234567")] {
            let no = cleared_head(&map, "fix/x", given).unwrap_err();
            assert!(no.why.contains("in review and not cleared"), "{no}");
            let head = given.unwrap_or("<commit>");
            assert_eq!(
                no.next,
                format!("After its review: `./dev roadmap cleared 7 --head {head} --review <file>`.")
            );
        }
        // The control: a branch without an entry lands as it did, with a line that says so.
        let (head, line) = cleared_head(&map, "fix/y", Some("1234567")).unwrap();
        assert!(head.as_deref() == Some("1234567") && line.unwrap().contains("fix/y has no entry"));
    }

    #[test]
    fn a_stop_is_exit_5_for_a_red_or_refusal_and_6_when_nothing_was_measured_and_the_rest_are_named() {
        let stopped = |kind| Ended::Stopped {
            branch: "a".into(),
            step: land::Step::Verdict,
            kind,
            why: "w".into(),
            next: "n".into(),
        };
        let asked = ["a".to_string(), "b".to_string()];
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        for (kind, code) in [(StopKind::Red, 5), (StopKind::Refused, 5), (StopKind::NotMeasured, 6)] {
            let r = report(&[stopped(kind)], &asked, "id", folder, vec![]);
            assert_eq!(r.exit.code(), code);
            assert!(r.text.contains("not started: b") && r.text.contains("Next step: n"), "{}", r.text);
        }
    }

    #[test]
    fn some_skipped_is_exit_4_listed_at_the_end_with_its_next_step_and_a_red_still_wins() {
        let skipped = Ended::Skipped {
            branch: "a".into(),
            step: land::Step::MergeMain,
            why: "conflict".into(),
            next: "merge origin/main in its own worktree".into(),
        };
        let landed = Ended::AlreadyLanded {
            branch: "b".into(),
            sha: "x".into(),
        };
        let asked = ["a".to_string(), "b".to_string()];
        let dir = tempfile::tempdir().unwrap();
        let r = report(&[skipped.clone(), landed], &asked, "id", dir.path(), vec![]);
        assert_eq!(r.exit.code(), 4);
        let tail = r.text.lines().rev().nth(1).unwrap_or_default().to_string();
        assert!(tail.contains("a: merge origin/main in its own worktree"), "{}", r.text);
        let red = Ended::Stopped {
            branch: "b".into(),
            step: land::Step::Verdict,
            kind: StopKind::Red,
            why: "w".into(),
            next: "n".into(),
        };
        assert_eq!(report(&[skipped, red], &asked, "id", dir.path(), vec![]).exit.code(), 5);
    }

    /// A renewal of the installed `run` that failed changes nothing about the landing, so it must not go under in the lines about it.
    #[test]
    fn what_a_landing_warned_of_is_its_last_word() {
        let failed = "::warning::the installed `run` was NOT renewed".to_string();
        let landed = Ended::Landed {
            branch: "a".into(),
            sha: "x".into(),
            onto: "w".into(),
            run: 7,
            merged: false,
            notes: vec![failed.clone(), "worktrees: none".into()],
            leftovers: vec![],
        };
        let r = report(&[landed], &["a".into()], "id", std::path::Path::new("x"), vec!["health".into()]);
        assert_eq!((r.exit.code(), r.text.lines().last()), (0, Some(failed.as_str())));
    }

    #[test]
    fn a_cleared_head_is_split_off_only_when_it_is_a_sha() {
        assert_eq!(split_cleared("fix/x"), ("fix/x".into(), None));
        assert_eq!(split_cleared("fix/x@AbCdEf1"), ("fix/x".into(), Some("abcdef1".into())));
        assert_eq!(
            split_cleared(&format!("fix/x@{}", "a".repeat(40))),
            ("fix/x".into(), Some("a".repeat(40)))
        );
        // Too short, too long or not hex: part of the name (git allows an `@`), so check_branch and git judge it.
        for odd in ["fix/x@abc12", "fix/x@zzzzzzzz", &format!("fix/x@{}", "a".repeat(41)), "@abcdef1"] {
            assert_eq!(split_cleared(odd), (odd.to_string(), None), "{odd}");
        }
        assert_eq!(split_cleared("a@b@abcdef1"), ("a@b".into(), Some("abcdef1".into())));
    }
}
