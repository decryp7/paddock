//! `./dev merge sync-member <train>`: lists what the author re-applies after merging the train into a member branch (read-only).
//!
//! The failure it prevents (three times, the last c156ba72a): the train merged a member and reverted it, and the author then
//! merged the train into the member branch. Git takes the train's revert as the newer change, so the member's own work is deleted
//! again. Common practice for it is git's howto "revert a faulty merge": revert the revert after the merge of the train. This
//! prints those commands and runs nothing, so no step can half-finish and no conflict can lose work.
//!
//! Run it BEFORE `git merge <train>`: it reads `member..train`, and a merged revert is no longer in that range. It lists
//!
//! - for each live train revert of a merge of this member's own branch (the merge's `Paddock-Member` trailer, else the old reading of its subject, equals the branch, with or without a
//!   remote prefix such as `origin/`): the `git revert <revert>` to run after the merge, oldest revert first;
//! - for a revert of another branch's merge that this member holds: a `::warning::` (re-base on the train, or land that branch
//!   first): that work is not this member's to re-apply.
//!
//! Run it AFTER the merge too: with the train in HEAD (the sync tip), it also runs the fast static rows on that tip
//! ([`static_rows`]: conformance, the gate register, Clippy and the Windows Clippy of the workspaces the member touches, the goldens its change reaches and the
//! `overlap-tests` row (the tests of the packages the member and main both changed, ER-21), through
//! `check --pre-push --only ... --base <train>`), prints each row, and a failing or unmeasured row is exit 5 or 6 with one `::error::`
//! ("fix on the member, then re-sync"). `--no-static "<reason>"` skips them and logs the reason. Once they pass it dispatches the
//! member's own CI trial ([`trial_dispatch`]: the member's affected jobs on the train, the run id printed; `--no-trial "<reason>"`
//! skips it). Before the rows it makes the sync tip's worktree ready ([`prerequisites`]: the eager entries of docs/prerequisites.toml and
//! what the generators its change makes due `need`), so a row never prepares anything (ER-45) and a tree that is not ready ends the command
//! as NOT MEASURED. Apart from those git-ignored prerequisites the command changes no file of the checkout; the trial pushes only the
//! scratch ref `trial/<member>`.

use super::reverted_base::live_for_member;
use super::static_rows::{self, StaticGates};
use super::trial_dispatch::{self, Dispatcher, Pusher};
use crate::git::{Git, short};
use crate::prerequisites;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::Path;

/// Whether the merge of `branch` (from a train merge subject) is the member's own: the same name with or without a remote prefix, and
/// a sync branch (`sync/<member>`, `sync/<member>/<sha>`, the integrator's branch for the member) is its member's.
pub fn is_own(branch: &str, member: &str) -> bool {
    trial_dispatch::member_key(branch) == trial_dispatch::member_key(member)
}

/// The member's branch name: `member` as given, else the branch HEAD is on.
fn member_name(git: &Git, member: Option<&str>) -> Result<String, String> {
    if let Some(m) = member {
        return Ok(m.to_string());
    }
    git.text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|b| b.trim().to_string())
        .map_err(|e| e.explain("HEAD is not on a branch, so the member's name is unknown"))
}

/// The member's commit through the one resolver (decision 364: origin's pushed head, never a local copy), against what this sync is
/// built on (`basis`: the member's tip before it merged the train, or HEAD before the merge). One `::warning::` line each when a local
/// branch of the name differs from origin's, when the sync is not built on origin's head (both commits and the fix), or when the name has
/// no pushed copy; nothing when the sync is built on origin's head.
fn member_head_line(git: &Git, name: &str, basis: &str) -> Vec<String> {
    let member = trial_dispatch::member_key(name);
    let mut lines = Vec::new();
    match super::member_commit::resolve(git, member) {
        Err(why) => lines.push(format!(
            "::warning::merge sync-member: the member's pushed head is not known: {why}"
        )),
        Ok(r) => {
            if let Some(stale) = r.stale_local {
                lines.push(format!("::warning::merge sync-member: {stale}"));
            }
            if r.sha != basis {
                lines.push(format!(
                    "::warning::merge sync-member: this sync is built on {}, but {member}'s pushed head is {}: the train merges origin's head. Next step: merge `origin/{member}` here (or push the member), then run this again.",
                    short(basis),
                    short(&r.sha)
                ));
            }
        }
    }
    lines
}

/// The member's tip before it merged the train: the first parent of the oldest merge on HEAD's first-parent line that brought the
/// train in (the train is an ancestor of its second parent and not of its first). `HEAD` itself when no merge did (a fast-forward).
fn pre_merge_tip(git: &Git, train: &str, head: &str) -> Result<String, String> {
    let log = git.text(&["log", "--first-parent", "--merges", "--format=%H %P", head])?;
    let mut found = None;
    for line in log.lines() {
        let ids: Vec<&str> = line.split_whitespace().collect();
        if let [_, first, second, ..] = ids.as_slice()
            && git.is_ancestor(train, second)?
            && !git.is_ancestor(train, first)?
        {
            found = Some((*first).to_string());
        }
    }
    Ok(found.unwrap_or_else(|| head.to_string()))
}

/// What making the sync tip's worktree ready said: the lines to print, the exit and the data.
pub struct Made {
    /// One line per prerequisite, and one `::error::` line for each that is not ready.
    pub text: Vec<String>,
    /// `Ok` only when every prerequisite asked for is ready.
    pub exit: paddock_cli::Exit,
    /// The structured answer.
    pub data: serde_json::Value,
}

/// Makes the prerequisites of docs/prerequisites.toml ready in the sync tip's worktree before the rows run: the eager ones and `needs`
/// (what the generators the member's change makes due need). Behind a trait so the tests run the flow without a download or a build.
pub trait Readiness {
    /// Makes ready the eager entries and `needs` in `root`; `Ok(None)` when the tree declares no register; `Err` is why it could not try.
    fn ready(&self, root: &Path, needs: &[String]) -> Result<Option<Made>, String>;
}

/// The real step: [`prerequisites::ready_in`], one lock per worktree.
pub struct RealReady;

impl Readiness for RealReady {
    fn ready(&self, root: &Path, needs: &[String]) -> Result<Option<Made>, String> {
        let log = |l: &str| eprintln!("{l}");
        Ok(prerequisites::ready_in(root, needs, true, &log)?.map(|(reg, lines)| Made {
            text: prerequisites::run::render(&reg, &lines, "error"),
            exit: prerequisites::run::exit_of(&lines),
            data: json!(
                lines
                    .iter()
                    .map(|l| json!({"id": l.id, "ready": l.verdict.is_ready()}))
                    .collect::<Vec<_>>()
            ),
        }))
    }
}

/// The prerequisites the generators this member's change makes due `need` (`docs/generators.toml`, `needs`): the change is the sync tip
/// against the train. A registry or a change that cannot be read gives none, and says so; the rows then name what is missing (ER-33).
fn needs_of_change(root: &Path, git: &Git, train_tip: &str) -> (Vec<String>, Option<String>) {
    // A tree with no generator registry has no generator to need anything.
    if !root.join(crate::generators::registry::PATH).exists() {
        return (Vec::new(), None);
    }
    let reg = match crate::generators::load(root) {
        Ok(r) => r,
        Err(_) => {
            return (
                Vec::new(),
                Some("the generator registry cannot be read (run `./dev gen check` for the cause)".to_string()),
            );
        }
    };
    let changed = match git.changed_paths(train_tip, "HEAD") {
        Ok(c) => c,
        Err(e) => return (Vec::new(), Some(format!("the paths the member changed cannot be listed ({e})"))),
    };
    let mut needs: Vec<String> = Vec::new();
    for n in reg.due(&changed).iter().flat_map(|g| g.needs.iter()) {
        if !needs.contains(n) {
            needs.push(n.clone());
        }
    }
    (needs, None)
}

/// The readiness step on the sync tip (and, for `merge ready-check`, on the test merge of a branch against the base: the one step, ER-22): the lines to print (and the data), and the step that ends the command when something is not ready
/// (rows on a tree that lacks what they read would only say NOT MEASURED, one by one).
pub(super) fn prepare(
    root: &Path,
    git: &Git,
    train_tip: &str,
    ready: &dyn Readiness,
) -> (Vec<String>, serde_json::Value, Option<static_rows::Step>) {
    let (needs, why) = needs_of_change(root, git, train_tip);
    let mut text: Vec<String> = why
        .map(|w| {
            vec![format!(
                "::warning::merge sync-member: {w}, so only the eager prerequisites are made; a row that needs another says NOT MEASURED with `./dev worktree ready --needs <id>`"
            )]
        })
        .unwrap_or_default();
    match ready.ready(root, &needs) {
        Ok(None) => (text, json!({"outcome": "no register"}), None),
        Ok(Some(made)) => {
            text.extend(made.text);
            let data =
                json!({"outcome": if made.exit == paddock_cli::Exit::Ok { "ready" } else { "not ready" }, "prerequisites": made.data});
            if made.exit == paddock_cli::Exit::Ok {
                (text, data, None)
            } else {
                let blocked = static_rows::Step {
                    text: vec![
                        "static rows not run: the sync tip's worktree is not ready (above); fix it, then run this command again"
                            .to_string(),
                    ],
                    data: json!({"outcome": "not run", "why": "the worktree is not ready"}),
                    exit: made.exit,
                };
                (text, data, Some(blocked))
            }
        }
        Err(why) => {
            text.push(format!(
                "::error::merge sync-member: the prerequisites NOT MEASURED: {why}. Next step: run `./dev worktree ready` in this worktree, then run this command again; rows on a tree that is not ready are not run."
            ));
            let blocked = static_rows::Step {
                text: vec!["static rows not run: the sync tip's worktree could not be made ready".to_string()],
                data: json!({"outcome": "not run", "why": "the prerequisites are not measured"}),
                exit: paddock_cli::Exit::NotMeasured,
            };
            (text, json!({"outcome": "not measured", "why": why}), Some(blocked))
        }
    }
}

/// The escapes and the trial's wait, from the command line.
pub struct Options<'a> {
    /// `--no-static <reason>`: skip the static rows.
    pub no_static: Option<&'a str>,
    /// `--no-trial <reason>`: do not dispatch the member's CI trial.
    pub no_trial: Option<&'a str>,
    /// `--no-rule54 <reason>`: do not switch the apps the member reaches on in its trial, and do not require it (decisions 281 and 306).
    pub no_rule54: Option<&'a str>,
    /// `--trial-max <duration>`: the longest the dispatch waits for a busy runner.
    pub trial_max: &'a str,
    /// `--reland <revert>` (repeatable): reverts of the member's own earlier merge that the sync tip re-applies, besides the ones
    /// found in its history; the trial's merge carries `Reverted:` lines for them.
    pub relands: &'a [String],
}

/// Lists the commands and warnings, then (the train merged) runs the static rows on the sync tip and, once they pass, dispatches
/// the member's own CI trial.
pub fn command(root: Option<&Path>, train: &str, member: Option<&str>, opts: &Options) -> Result<Report, CliError> {
    command_with(
        root,
        train,
        member,
        opts,
        &Ports {
            rows: &static_rows::Real,
            ready: &RealReady,
            pusher: &trial_dispatch::RealPush,
            dispatcher: &trial_dispatch::Real,
            look: &super::member_rule54::Real,
        },
    )
}

/// What the command starts besides git: the static rows, the readiness step, the push and the dispatch (the tests hand stand-ins).
struct Ports<'a> {
    rows: &'a dyn StaticGates,
    ready: &'a dyn Readiness,
    pusher: &'a dyn Pusher,
    dispatcher: &'a dyn Dispatcher,
    look: &'a dyn super::member_rule54::Look,
}

/// [`command`] with its ports given.
fn command_with(root: Option<&Path>, train: &str, member: Option<&str>, opts: &Options, ports: &Ports<'_>) -> Result<Report, CliError> {
    let Ports {
        rows,
        ready,
        pusher,
        dispatcher,
        look,
    } = *ports;
    let (no_static, no_trial) = (opts.no_static, opts.no_trial);
    if no_trial.is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--no-trial needs a reason.")
            .with_hint("Say why, for example --no-trial \"docs-only member, no job of its own to run\"."));
    }
    if opts.no_rule54.is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--no-rule54 needs a reason.")
            .with_hint("Say why, for example --no-rule54 \"docs-only member, it reaches no release app\"."));
    }
    if no_static.is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--no-static needs a reason.")
            .with_hint("Say why, for example --no-static \"docs-only sync, the rows ran on the last tip\"."));
    }
    let root = crate::repo_root::repo_root(root)?;
    let git = Git::new(&root);
    let step = |why: String, next: &str| CliError::failure(format!("::error::merge sync-member: {why}. Next step: {next}"));
    if let Some(m) = member {
        super::member::refuse_flat_sync_ref(m)?;
    }
    let name = member_name(&git, member).map_err(|e| step(e, "check out the member's branch, or pass --member <branch>"))?;
    let train_tip = git
        .text(&["rev-parse", "--verify", &format!("{train}^{{commit}}")])
        .map(|t| t.trim().to_string())
        .map_err(|e| {
            step(
                e.to_string(),
                "run `git fetch origin` and give the train's full ref, for example origin/train/<date>-<n>",
            )
        })?;
    let head = git
        .text(&["rev-parse", "--verify", "HEAD^{commit}"])
        .map(|t| t.trim().to_string())
        .map_err(|e| step(e.to_string(), "run it inside the member's worktree"))?;
    // After `git merge <train>` the train is in HEAD and `member..train` is empty: read from the train merge's first parent, the
    // member's pre-merge tip, and leave out what a later commit of HEAD already re-applied.
    let (basis, after) = if git.is_ancestor(&train_tip, &head).map_err(|e| step(e, "run `git status`"))? {
        (
            pre_merge_tip(&git, &train_tip, &head).map_err(|e| step(e, "run `git log --first-parent` to find the merge"))?,
            true,
        )
    } else {
        (head.clone(), false)
    };
    let mut reverts = live_for_member(&git, &train_tip, &basis).map_err(|e| step(e, "fix what is named, then run it again"))?;
    let mut done = 0;
    // The reverts of merges that HEAD already re-applies (a `git revert` of the revert is in train..HEAD) are counted, not listed.
    if after {
        let mut open = Vec::new();
        for r in reverts {
            let hit = super::reverted_base::reapplied(&git, &r.1, &train_tip, &head).map_err(|e| step(e, "run `git log` to see why"))?;
            if hit {
                done += 1;
            } else {
                open.push(r);
            }
        }
        reverts = open;
    }
    let (own, other): (Vec<_>, Vec<_>) = reverts.into_iter().partition(|(_, _, _, branch)| is_own(branch, &name));
    let mut text = vec![format!(
        "merge sync-member: {name} against {} ({}): {} revert(s) of this member's own merges to re-apply, {} of other branches.{}",
        train,
        short(&train_tip),
        own.len(),
        other.len(),
        if after {
            format!(
                " The train is already merged: read from its merge's first parent {}; {done} already re-applied.",
                short(&basis)
            )
        } else {
            String::new()
        }
    )];
    text.extend(member_head_line(&git, &name, &basis));
    if !own.is_empty() {
        let lead = if after {
            "The train is merged; re-apply the member's work, oldest first".to_string()
        } else {
            format!("Merge the train first (`git merge {train}`), then re-apply the member's work, oldest first")
        };
        text.push(format!("{lead} (git's howto \"revert a faulty merge\": revert the revert):"));
        text.extend(
            own.iter()
                .map(|(m, r, s, _)| format!("  git revert {r}   # {} reverted the merge {} \"{s}\"", short(r), short(m))),
        );
    }
    for (m, r, s, branch) in &other {
        text.push(format!(
            "::warning::{} reverted the merge {} of {branch} (\"{s}\"), work this member holds but did not make: re-base on the train, or land {branch} first.",
            short(r),
            short(m)
        ));
    }
    // The reverts the trial's merge must carry: the member's own that the sync tip re-applies (the one reader `merge member` uses,
    // [`super::reland::own_relands`]), and the ones named with `--reland`.
    let mut relands: Vec<String> = if after {
        super::reland::own_relands(&git, &train_tip, &head, &name).map_err(|e| step(e, "name the reverts with --reland"))?
    } else {
        Vec::new()
    };
    for given in opts.relands {
        let full = git
            .text(&["rev-parse", "--verify", &format!("{given}^{{commit}}")])
            .map(|t| t.trim().to_string())
            .map_err(|e| {
                CliError::usage(format!("--reland {given} is not a commit: {e}"))
                    .with_hint("Give the revert commit the train made of the member's merge (a sha the list above names).")
            })?;
        if !relands.contains(&full) {
            relands.push(full);
        }
    }
    let mut ready_text: Vec<String> = Vec::new();
    let mut ready_data = json!({"outcome": "not run"});
    let step = match (no_static, after) {
        (Some(reason), _) => static_rows::skipped(reason.trim()),
        (None, false) => static_rows::not_yet(train),
        (None, true) => {
            // The member's fork point from main: the merge base of its pre-merge tip and the train. Main's side of the overlap is
            // `fork..train`, the member's is the sync tip's change against the train (`check --pre-push --base`).
            let fork = git
                .text(&["merge-base", &basis, &train_tip])
                .map(|t| t.trim().to_string())
                .map_err(|e| e.to_string())
                .and_then(|t| {
                    if t.is_empty() {
                        Err("git printed no merge base".to_string())
                    } else {
                        Ok(t)
                    }
                });
            // The merged tree is made ready before its rows read it (ADR NEW-worktree-ready, WP-2): a row never prepares anything.
            let (lines, data, blocked) = prepare(&root, &git, &train_tip, ready);
            ready_text = lines;
            ready_data = data;
            match blocked {
                Some(stop) => stop,
                None => static_rows::interpret(rows.run(&root, &train_tip, &fork), short(&train_tip)),
            }
        }
    };
    text.extend(ready_text);
    text.extend(step.text.iter().cloned());
    // Rule 54 (decision 306): the apps the member reaches through a shared crate or an inactive app's build inputs are switched on in
    // its ONE trial. The reach is read at HEAD (the sync tip, or the member itself before the merge); merges of main and of the train
    // do not make it another head.
    let bases = ["origin/main".to_string(), train_tip.clone()];
    let required = if opts.no_rule54.is_some() {
        Ok(Default::default())
    } else {
        look.required(&root, &head, &bases)
    };
    let activate: Vec<String> = required.iter().flatten().cloned().collect();
    // The trial follows the static rows: only a sync tip they passed (or that `--no-static` let through, logged) is worth a CI run.
    let trial = match (no_trial, after, step.exit) {
        (Some(reason), _, _) => trial_dispatch::skipped(reason.trim()),
        (None, false, _) => trial_dispatch::not_run("the train is not merged into HEAD yet; run this again after `git merge`"),
        (None, true, e) if e != paddock_cli::Exit::Ok => trial_dispatch::not_run("the static rows did not pass: fix them first"),
        (None, true, _) => {
            // The integrator works on `sync/<member>`: the refs are named by the member, not by that branch.
            let branch = trial_dispatch::member_key(&name).to_string();
            // The trial merges what origin holds, so the sync tip goes there first, as a NEW scratch ref named by the synced commit,
            // `sync/<member>/<short sha>` (the integrator's push; the member's own branch is the author's). A re-sync is a new commit and so
            // a new ref: a plain push, never a force or a lease. The trial is then of that ref, and `merge check` reads the same name.
            let synced = crate::trailers::sync_ref(&branch, &head);
            match trial_dispatch::trial_dir(&root) {
                Err(why) => trial_dispatch::not_pushed(&synced, &why),
                // An old flat `sync/<member>` would clash with the new ref: said before the push, naming the old ref. First the
                // ones on origin (the authority: a push to one leaves its remote-tracking ref here), then the leftovers in this clone.
                Ok(dir) => match pusher.flat_refs(&root, &dir, &branch) {
                    Err(why) => trial_dispatch::not_pushed(&synced, &why),
                    Ok(old) if !old.is_empty() => trial_dispatch::flat_ref_blocks(&old, &synced),
                    Ok(_) => match trial_dispatch::local_flat_refs(&git, &branch) {
                        Err(why) => trial_dispatch::not_pushed(&synced, &why),
                        Ok(local) if !local.is_empty() => trial_dispatch::local_flat_ref_blocks(&local, &synced),
                        Ok(_) => match pusher.push(&root, &dir, &synced, opts.trial_max) {
                            Ok(()) => trial_dispatch::interpret(
                                dispatcher.dispatch(
                                    &root,
                                    &dir,
                                    &synced,
                                    train,
                                    opts.trial_max,
                                    &trial_dispatch::Extra {
                                        relands: &relands,
                                        activate: &activate,
                                    },
                                ),
                                &synced,
                                train,
                            ),
                            Err(why) => trial_dispatch::not_pushed(&synced, &why),
                        },
                    },
                },
            }
        }
    };
    text.extend(trial.text.iter().cloned());
    let rule54 = match (&required, opts.no_rule54) {
        (_, Some(reason)) => super::member_rule54::skipped(reason.trim()),
        (Ok(apps), None) => super::member_rule54::dispatched_with(apps),
        (Err(why), None) => super::member_rule54::not_run(&format!("the member's reach could not be read: {why}")),
    };
    text.extend(rule54.text.iter().cloned());
    // The member's slow rows (decision 323): its push runs the host tests detached and records them for its head. A red record refuses the
    // member here, before the train spends a gate on it; a green one is named; a missing or unfinished one is only said (the member gate
    // runs the rows itself, never a pass without them, ER-33).
    let slow_state = super::member_slow::Look::reuse(
        &super::member_slow::Real,
        &root,
        &head,
        &["origin/main".to_string(), train_tip.clone()],
    );
    let slow = super::member_slow::refusal(&slow_state).unwrap_or_else(|| super::generator_step::Step {
        text: super::member_slow::note(&slow_state).into_iter().collect(),
        data: json!({"outcome": "not red"}),
        exit: paddock_cli::Exit::Ok,
    });
    text.extend(slow.text.iter().cloned());
    let exit = [step.exit, trial.exit, rule54.exit, slow.exit]
        .into_iter()
        .find(|e| *e != paddock_cli::Exit::Ok)
        .unwrap_or(paddock_cli::Exit::Ok);
    let item = |(m, r, s, b): &(String, String, String, String)| json!({"merge": m, "revert": r, "subject": s, "branch": b});
    Ok(Report::new(
        json!({"member": name, "train": train_tip, "own": own.iter().map(item).collect::<Vec<_>>(), "other": other.iter().map(item).collect::<Vec<_>>(), "ready": ready_data, "static": step.data, "trial": trial.data, "rule54": rule54.data, "slow": slow.data}),
        text.join("\n"),
    )
    .with_exit(exit))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::cell::RefCell;

    /// A readiness stand-in: it records what it was asked for and answers what the test gives it.
    struct FakeReady {
        asked: RefCell<Vec<Vec<String>>>,
        answer: fn() -> Result<Option<Made>, String>,
    }

    impl Readiness for FakeReady {
        fn ready(&self, _root: &Path, needs: &[String]) -> Result<Option<Made>, String> {
            self.asked.borrow_mut().push(needs.to_vec());
            (self.answer)()
        }
    }

    fn made(exit: paddock_cli::Exit) -> Result<Option<Made>, String> {
        Ok(Some(Made {
            text: vec!["ready: node-modules current (0.0 s)".into()],
            exit,
            data: json!([]),
        }))
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let out = crate::git_env::git()
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A repository whose train tip is `base` and whose HEAD changes `lib/x.rs`, which the generator `g` marks and `g` needs `libduckdb`.
    fn member() -> (tempfile::TempDir, String) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        git_in(p, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(p.join("docs")).unwrap();
        std::fs::create_dir_all(p.join("lib")).unwrap();
        std::fs::write(
            p.join("docs/generators.toml"),
            "version = 1\n[[generator]]\nid = \"g\"\nwhat = \"w\"\ncheck = [\"true\"]\nregenerate = \"true\"\npaths = [\"lib/**\"]\ncost = \"fast\"\nneeds = [\"libduckdb\"]\n\
             [[generator]]\nid = \"h\"\nwhat = \"w\"\ncheck = [\"true\"]\nregenerate = \"true\"\npaths = [\"other/**\"]\ncost = \"fast\"\nneeds = [\"node-modules\"]\n",
        )
        .unwrap();
        std::fs::write(
            p.join("docs/prerequisites.toml"),
            "version = 1\n[[prerequisite]]\nid = \"libduckdb\"\nwhat = \"w\"\nscope = \"worktree\"\nwhen = \"on-demand\"\ncost = \"heavy\"\ncheck = \"setup\"\nsetup = \"./dev x\"\nlock = \"l\"\nowner = \"o\"\n\
             [[prerequisite]]\nid = \"node-modules\"\nwhat = \"w\"\nscope = \"worktree\"\nwhen = \"eager\"\ncost = \"fast\"\ncheck = \"setup\"\nsetup = \"./dev y\"\nlock = \"l\"\nowner = \"o\"\n",
        )
        .unwrap();
        std::fs::write(p.join("lib/x.rs"), "1\n").unwrap();
        git_in(p, &["add", "-A"]);
        git_in(p, &["commit", "-q", "-m", "base"]);
        let base = git_out(p, &["rev-parse", "HEAD"]);
        std::fs::write(p.join("lib/x.rs"), "2\n").unwrap();
        git_in(p, &["commit", "-q", "-am", "feat: member"]);
        (d, base)
    }

    #[test]
    fn the_readiness_step_asks_for_what_the_generators_the_change_makes_due_need_and_for_no_other() {
        let (d, base) = member();
        let git = Git::new(d.path());
        let fake = FakeReady {
            asked: RefCell::new(Vec::new()),
            answer: || made(paddock_cli::Exit::Ok),
        };
        let (text, data, stop) = prepare(d.path(), &git, &base, &fake);
        assert!(stop.is_none(), "ready: the rows go on");
        // `g` is due (lib/x.rs changed) and needs libduckdb; `h` is not due, so node-modules is not asked for beyond the eager ones.
        assert_eq!(fake.asked.borrow().as_slice(), [vec!["libduckdb".to_string()]]);
        assert!(text.iter().any(|l| l.contains("node-modules current")), "{text:?}");
        assert_eq!(data["outcome"], "ready");
    }

    #[test]
    fn a_tree_that_is_not_ready_or_cannot_be_tried_ends_the_command_not_measured_and_no_register_goes_on() {
        let (d, base) = member();
        let git = Git::new(d.path());
        let not_ready = FakeReady {
            asked: RefCell::new(Vec::new()),
            answer: || made(paddock_cli::Exit::NotMeasured),
        };
        let (_, data, stop) = prepare(d.path(), &git, &base, &not_ready);
        let stop = stop.expect("not ready: the rows must not run");
        assert_eq!(stop.exit, paddock_cli::Exit::NotMeasured);
        assert_eq!(data["outcome"], "not ready");
        let broken = FakeReady {
            asked: RefCell::new(Vec::new()),
            answer: || Err("the lock is held".to_string()),
        };
        let (text, _, stop) = prepare(d.path(), &git, &base, &broken);
        assert_eq!(stop.expect("an unreadable step is not a pass").exit, paddock_cli::Exit::NotMeasured);
        assert!(
            text.iter()
                .any(|l| l.contains("::error::") && l.contains("the lock is held") && l.contains("Next step")),
            "{text:?}"
        );
        // Control: a repository with no register has nothing to prepare, and the rows go on.
        let none = FakeReady {
            asked: RefCell::new(Vec::new()),
            answer: || Ok(None),
        };
        assert!(prepare(d.path(), &git, &base, &none).2.is_none());
    }

    #[test]
    fn a_branch_is_the_members_own_with_or_without_the_remote_prefix_and_no_other() {
        assert!(is_own("feat/x", "feat/x"));
        assert!(is_own("feat/x", "origin/feat/x"));
        assert!(is_own("origin/feat/x", "feat/x"));
        assert!(!is_own("feat/y", "feat/x"));
        assert!(!is_own("feat/x2", "feat/x"));
        assert!(!is_own("fix/feat/x", "feat/x"));
    }
}
