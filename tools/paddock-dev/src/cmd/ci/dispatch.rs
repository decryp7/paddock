// ci-runs-reader: a builder's trial after a red trial reads the trial ref's runs through the failed-first guard's reader (read_train, trial_round), never for a verdict
use crate::ci_runs::{SERVER, dispatch, dispatch_guards, dispatch_queue, find_root, landing, reservation, token_from, trial};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 480;

/// Dispatch a workflow at once: no wait for another run on a runner class (each runner queues its own jobs, decision 783). A
/// non-landing dispatch first yields to a queued landing run of its workflow, at most --max, and the log names the other runs in
/// flight on the workflow's macOS or Windows runner.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file in `.gitea/workflows` (`dyno-release.yml`).
    workflow: String,
    /// The branch or tag to run it on.
    #[arg(long = "ref", value_name = "REF", required_unless_present = "trial", conflicts_with = "trial")]
    git_ref: Option<String>,
    /// The trial before approval (ADR 0098 WP-4): merge this branch's head onto the open train (origin/main when none is open) in
    /// the tool's own clone, report a conflict or a merge-check finding instead of dispatching, push `trial/<branch>` and
    /// dispatch it with `base` = the target's sha; after a red trial it dispatches that run's failed-only round (`since_run`) instead,
    /// and the whole trial once a round is green (user decision 759). The branch's one CI run (rule 50 (a)); the scratch clone lives in
    /// the trial folder (`--trial-dir`, else git config `paddock.trialDir`, else PADDOCK_TRIAL_DIR, else `<dev-targets>/trials`). Needs GITEA_TOKEN with write access.
    #[arg(long, value_name = "BRANCH")]
    trial: Option<String>,
    /// With --trial: merge onto this ref (for example `origin/train/2026-11-13-8`) instead of the open train.
    #[arg(long, value_name = "REF", requires = "trial")]
    onto: Option<String>,
    /// With --trial: the scratch folder, instead of `paddock.trialDir`, PADDOCK_TRIAL_DIR or `<dev-targets>/trials`.
    #[arg(long, value_name = "DIR", requires = "trial")]
    trial_dir: Option<PathBuf>,
    /// With --trial: a revert on the target of this member's own earlier merge, which the member re-applies (repeatable). The trial's
    /// merge carries a `Reverted:` line for each file the revert changed, so the merge check accepts the re-add.
    #[arg(long, value_name = "REVERT", requires = "trial")]
    reland: Vec<String>,
    /// With --trial: apps (comma separated) to switch on in the trial's own `docs/ci-active-apps.toml`, so their app legs run in this
    /// one `ci.yml` trial on every OS (user decision 306: a member that reaches an inactive app through a shared crate or its inputs).
    /// The trial merge keeps its two parents; its tree differs from the merge only in that file. Nothing of the branch is changed.
    #[arg(long, value_name = "APPS", value_delimiter = ',', requires = "trial")]
    activate: Vec<String>,
    /// A workflow input, `key=value` (repeat for more).
    #[arg(long = "input", value_name = "KEY=VALUE")]
    inputs: Vec<String>,
    /// The longest to wait for a busy runner, for example 30m. Required: the wait always ends. With --trial it counts from the
    /// dispatch: the wait for the trial's turn in the queue (trains and rule 54 first, two builder trials at once) is bounded by the
    /// shared queue backstop and never by --max, and prints its place and what it waits behind (user decision 390).
    #[arg(long, value_name = "DURATION")]
    max: String,
    /// How often to look (default 15s).
    #[arg(long, value_name = "DURATION")]
    interval: Option<String>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
    /// The checkout whose `.gitea/workflows` is read (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// Declare the run a landing (what `./dev land` sends): the dispatch token says so (`<nonce>.<kind>.landing`), and the run then
    /// writes test-cache records, publishes the tool, switches on the apps its plan reaches and goes first (`ci_runs::role`, the one
    /// reader of a run's role). Only a branch: not main, not a tag, not a trial.
    #[arg(long, conflicts_with = "trial")]
    landing: bool,
    /// With `--landing`: the commit of main that the branch was made ready for (what `./dev land` sends; default: main on origin now). A
    /// branch to which `./dev land` would still add a commit gets no run: that run would test a commit that never lands.
    #[arg(long, value_name = "COMMIT", requires = "landing")]
    main: Option<String>,
    /// Override of the failed-first guard (ER-10, on any branch since user decision 759): dispatch a full run although the branch's last
    /// full run is red and no failed-only round is green on the head. The reason is logged.
    #[arg(long, value_name = "REASON")]
    full_anyway: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// Refuses a landing's run on a branch to which `./dev land` would still add a commit ([`crate::land::still`]).
fn lands_as_it_is(root: &std::path::Path, git_ref: &str, main: Option<&str>) -> Result<(), CliError> {
    let branch = git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref);
    match crate::land::still::still_to_add(root, branch, main) {
        Ok(to_add) if to_add.is_empty() => Ok(()),
        Ok(to_add) => Err(CliError::refused(format!(
            "not dispatched: `./dev land` would still add to {branch}: {}. Another commit lands then, and this run would count for nothing.",
            to_add.join("; ")
        ))
        .with_hint(format!("Run `./dev land {branch}`: it adds that and starts the run itself."))),
        Err(why) => Err(CliError::new(
            paddock_cli::Exit::NotMeasured,
            format!("not dispatched: whether `./dev land` would still add a commit to {branch} is not known: {why}."),
        )
        .with_hint("Repair what the message names, then dispatch again.")),
    }
}

/// `ci dispatch`: waits while a run shares the workflow's single-machine runner class, then dispatches.
fn execute(a: &Args) -> Result<Report, CliError> {
    let hint = "Run `./dev ci dispatch --help`.";
    // Its own tool would do each step of such a run, and it may lack the guard that the branch measures.
    if let Some(why) = a
        .trial
        .iter()
        .chain(&a.git_ref)
        .find_map(|r| crate::trailers::measurement_refusal(r))
    {
        return Err(CliError::usage(format!("not dispatched: {why}"))
            .with_hint("To run its tests on a CI machine: `./dev ci run-test`, which uses main's tool for the job's own steps."));
    }
    let token =
        token_from(std::env::var("GITEA_TOKEN").ok()).map_err(|e| e.with_hint("The dispatch needs a token that can write Actions."))?;
    let root = a
        .root
        .clone()
        .or_else(|| std::env::current_dir().ok().and_then(|d| find_root(&d)))
        .ok_or_else(|| CliError::usage("not inside a repository checkout.").with_hint("Pass --root <checkout>."))?;
    let read = |name: &str| dispatch::workflow_text(&root, name);
    let mut inputs = a.inputs.clone();
    let mut git_ref = a.git_ref.clone().unwrap_or_default();
    let mut trial = None;
    // The turn of a builder's trial in the queue, held (its ticket file and lock) until this command ends: the trial ref is pushed,
    // the workflow dispatched and its run found while the turn is held, so the next trial counts this one (ER-51).
    let mut turn: Option<dispatch_queue::Ticket> = None;
    let mut reach = crate::health::CurlReach;
    let mut health = crate::health::Health::new(crate::health::real_services(&a.server, "dispatch", false), &mut reach);
    // The train always goes first (2026-11-16): while a train's CI sequence holds its local reservation, a run that is not a train's
    // (a trial, a member, a manual run) waits, at most --max, before anything is pushed. A `train/*` dispatch never waits here.
    // It runs after the arguments are parsed: bad arguments are refused at once, wherever the tool runs (run 8208).
    if a.landing && crate::ci_runs::role::of_dispatch(&git_ref, true) != crate::ci_runs::role::Role::Landing {
        return Err(CliError::usage(format!("--landing needs a branch; `{git_ref}` is not one a landing can run on.")).with_hint(hint));
    }
    if a.landing {
        lands_as_it_is(&root, &git_ref, a.main.as_deref())?;
    }
    let max = crate::wait::parse_duration(&a.max).map_err(|e| CliError::usage(e).with_hint(hint))?;
    // One end for everything this command waits for and asks. A builder's trial begins it when its turn has come.
    let mut begun = crate::wait::begin(max);
    let waits = a.trial.is_some() || !crate::ci_runs::role::of_dispatch(&git_ref, a.landing).goes_first();
    let wait_for_trains = |left: std::time::Duration| -> Result<(), CliError> {
        match reservation::wait_real(left, &mut std::io::stderr()) {
            Ok(reservation::Free::Yes { .. }) => Ok(()),
            Ok(reservation::Free::StillHeld { holder }) => Err(CliError::failure(format!(
                "not dispatched: a train's CI sequence holds the runners ({holder})."
            ))
            .with_hint("Wait for the train's sequence to end, then dispatch again; the train always goes first.")),
            Err(e) => Err(CliError::failure(e).with_hint("Set PADDOCK_TRAIN_CI_LOCK_ROOT, or check `./dev places`.")),
        }
    };
    if let Some(branch) = &a.trial {
        // Everything that can be refused is refused before `trial/<branch>` is pushed: the branch name, the inputs, --max and
        // --interval (parsed with a stand-in ref and base), and the workflow (readable, its runner classes known).
        if !trial::valid_branch(branch) {
            return Err(CliError::usage(format!(
                "`{branch}` is not a branch name --trial accepts (letters, digits, . _ - and /)."
            ))
            .with_hint(hint));
        }
        let mut probe_inputs = inputs.clone();
        probe_inputs.push(format!("base={}", "0".repeat(40)));
        let probe_req = dispatch::parse_request(
            &a.workflow,
            &format!("trial/{branch}"),
            &probe_inputs,
            &a.max,
            a.interval.as_deref(),
            dispatch::LocalLanding::of_repo(root.clone()),
        )
        .map_err(|e| CliError::usage(e).with_hint(hint))?;
        let probe_classes = dispatch::request_classes(&probe_req, &read)
            .map_err(|e| CliError::usage(e).with_hint("Check the workflow name and --root."))?;
        // A builder's trial takes its turn in the one shared queue (user decision 390, `dispatch_queue`): trains and rule 54 go first, two
        // trials run at once, and the wait counts no --max. The queue covers what the two older waits covered (the train's local
        // reservation and a train run on the server), so it replaces them for a builder's trial. An integrator's member trial
        // (`trial/sync/...`) is train work and keeps them: the local reservation covers what the server cannot show (the gaps between
        // the workflows of a train's CI sequence, run 8166), the server wait what the lock cannot (a train run dispatched from
        // elsewhere). All of it comes before the trial ref is pushed, so a trial that never gets its turn leaves nothing on origin.
        if dispatch_queue::is_builder_trial(&probe_req.git_ref) {
            turn = Some(wait_for_turn(&probe_req, branch, &a.server, &a.repo, &token, &mut health)?);
            begun = crate::wait::begin(max);
        } else {
            wait_for_trains(begun.until.left(&begun.clock))?;
            let mut log = std::io::stderr();
            match dispatch::yield_to_trains(
                &mut begun.http,
                &dispatch::Target {
                    server: &a.server,
                    repo: &a.repo,
                    token: &token,
                },
                &probe_req,
                &dispatch::Classified {
                    classes: &probe_classes,
                    read: &read,
                },
                &mut begun.clock,
                &mut log,
                None,
            ) {
                Ok(Ok(_)) => {}
                Ok(Err(dispatch::Dispatched::RunnerOffline { runners })) => {
                    return Err(CliError::failure(format!("not dispatched: runner offline: {runners}."))
                        .with_hint("Bring the runner back online (the ::error:: line above names it), then dispatch again."));
                }
                Ok(Err(dispatch::Dispatched::StillBusy { last } | dispatch::Dispatched::ServiceDown { last })) => {
                    return Err(CliError::failure(format!("not dispatched: {last}."))
                        .with_hint("Wait for that train run with `./dev wait --ci-run <id> --max <duration>`, then dispatch again."));
                }
                Ok(Err(dispatch::Dispatched::Yes { .. })) => {
                    unreachable!("yield_to_trains never sends")
                }
                Err(e) => {
                    eprintln!("::error::dispatch: {e}");
                    return Err(CliError::failure(e).with_hint("Check the workflow name, GITEA_TOKEN's scope and the network."));
                }
            }
        }
        let (g, trial_ref, base) = trial_merge(a, &root, branch, &token)?;
        git_ref = trial_ref.clone();
        // User decision 759 (3): after a red trial, this trial is that run's failed-only round first; the whole trial follows once a
        // round is green. The runs are read with the failed-first guard's own reader; unreadable runs leave the whole trial (logged).
        let round = if dispatch_guards::takes_since_run(&a.workflow, &read) && !inputs.iter().any(|i| i.starts_with("since_run=")) {
            let mut http = CurlHttp;
            let mut client = crate::ci_runs::client::Client::new(&mut http, &a.server, &a.repo, &token);
            match dispatch_guards::read_train(&mut client, &a.workflow, &trial_ref) {
                Ok(runs) => dispatch_guards::trial_round(&runs),
                Err(e) => {
                    eprintln!("::warning::trial: the earlier runs of {trial_ref} could not be read ({e}); dispatching the whole trial");
                    None
                }
            }
        } else {
            None
        };
        match round {
            Some(red) => {
                eprintln!(
                    "::notice::trial: the last trial of {branch} is red (run {red}): this trial is its failed-only round (since_run={red}); \
                     dispatch the trial again once it is green for the whole trial (user decision 759)"
                );
                inputs.push(format!("since_run={red}"));
            }
            None => inputs.push(format!("base={base}")),
        }
        trial = Some((g, trial_ref));
    }
    if let Some(t) = &turn {
        eprintln!("dispatch: holding the queue turn of {} until this command ends", t.seen().label);
    }
    // A full train dispatch of ci.yml tests the train's diff from main's last complete commit (ADR 0117 WP-8, G1): the base is asked
    // before the request is built. Everything else (a member, a rerun, a tag, another workflow) is left as given.
    if trial.is_none() {
        let target = dispatch::Target {
            server: &a.server,
            repo: &a.repo,
            token: &token,
        };
        let pairs: Vec<(String, String)> = inputs
            .iter()
            .filter_map(|i| i.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();
        let with = landing::with_real_landing_base(&mut CurlHttp, &target, &root, &a.workflow, &git_ref, a.landing, pairs.clone());
        inputs.extend(with[pairs.len()..].iter().map(|(k, v)| format!("{k}={v}")));
    }
    let mut req = dispatch::parse_request(
        &a.workflow,
        &git_ref,
        &inputs,
        &a.max,
        a.interval.as_deref(),
        dispatch::LocalLanding::of_repo(root.clone()),
    )
    .map_err(|e| CliError::usage(e).with_hint(hint))?;
    req.landing = a.landing;
    if a.full_anyway.as_deref().is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--full-anyway needs a reason.").with_hint("Say why, for example --full-anyway \"test renamed\"."));
    }
    // The guard, before anything waits or is sent: failed-first on any branch (user decision 759); `dispatch_guards::applies` picks it.
    let guards = if trial.is_none() {
        train_guards(a, &root, &read, &token, &req)?
    } else {
        Vec::new()
    };
    // Guard A6 (ER-51): the run is found by the token this dispatch sends, never as "the newest run".
    let dispatch_id = declare_token(&mut req, a.landing, &read).map_err(|e| CliError::usage(e).with_hint(hint))?;
    if waits && trial.is_none() {
        wait_for_trains(begun.until.left(&begun.clock))?;
    }
    // ER-51: one of the two callers of the raw dispatch; the run it starts is then found by its dispatch token (find_run below).
    #[expect(
        clippy::disallowed_methods,
        reason = "`./dev ci dispatch` holds the run it starts: find_run by the dispatch token"
    )]
    let result = dispatch::run(
        &mut begun.http,
        &dispatch::Target {
            server: &a.server,
            repo: &a.repo,
            token: &token,
        },
        &req,
        &read,
        &mut begun.clock,
        &mut std::io::stderr(),
        Some(&mut health),
    );
    // A trial that was not dispatched leaves no `trial/<branch>` behind (best effort; `ci trial-prune` catches the rest). One that may run
    // keeps it.
    if let Some((g, trial_ref)) = &trial
        && !matches!(result, Ok(dispatch::Dispatched::Yes { .. }))
        && let Err(e) = crate::queue::real::CloneHold::take(&g.scratch, g.push_hold).and_then(|_held| trial::delete(g, trial_ref))
    {
        eprintln!("::warning::trial: {trial_ref} could not be deleted after the dispatch failed ({e}); run `./dev ci trial-prune`");
    }
    match result {
        Ok(dispatch::Dispatched::Yes { waited, doubt }) => {
            let sent = format!(
                "{} {} on {} after waiting {}.",
                if doubt.is_some() { "Perhaps dispatched" } else { "Dispatched" },
                req.workflow,
                req.git_ref,
                crate::wait::fmt_duration(waited)
            );
            let Some(id) = dispatch_id else {
                if let Some(why) = doubt {
                    return Err(not_known(
                        &format!("whether {} was dispatched is not known: {why}", req.workflow),
                        &req.git_ref,
                    ));
                }
                eprintln!(
                    "::warning::dispatch: {} declares no {} input, so its run cannot be found by a token; add the input and its run-name line (guard A6)",
                    req.workflow,
                    dispatch::DISPATCH_ID
                );
                return Ok(Report::new(
                    serde_json::json!({"dispatched": true, "waitedMs": waited.as_millis() as u64, "run": null, "guards": guards}),
                    sent,
                ));
            };
            let target = dispatch::Target {
                server: &a.server,
                repo: &a.repo,
                token: &token,
            };
            let sought = dispatch::Token {
                workflow: req.workflow.clone(),
                id: id.clone(),
                doubt,
            };
            let found = dispatch::find_run(
                &mut begun.http,
                &target,
                &sought,
                &mut begun.clock,
                begun.until,
                &mut std::io::stderr(),
            );
            match found {
                Ok(run) => Ok(Report::new(
                    serde_json::json!({"dispatched": true, "waitedMs": waited.as_millis() as u64, "run": run, "dispatchId": id, "guards": guards}),
                    format!("{sent}\nrun {run}"),
                )),
                Err(why) => {
                    eprintln!("::error::dispatch: {sent} {why}. Do not dispatch again.");
                    Err(not_known(&why, &req.git_ref))
                }
            }
        }
        Ok(dispatch::Dispatched::RunnerOffline { runners }) => {
            Err(CliError::failure(format!("not dispatched: runner offline: {runners}."))
                .with_hint("Bring the runner back online (the ::error:: line above names it), then dispatch again."))
        }
        Ok(dispatch::Dispatched::ServiceDown { last }) => Err(CliError::failure(format!("not dispatched: {last}."))
            .with_hint("Wait until Gitea answers (the ::error:: line above names it), then dispatch again.")),
        Ok(dispatch::Dispatched::StillBusy { last }) => Err(CliError::failure(format!("not dispatched: the runner stayed busy ({last})."))
            .with_hint("Wait for that run with `./dev wait --ci-run <id> --max <duration>`, then dispatch again.")),
        Err(e) => {
            eprintln!("::error::dispatch: {e}");
            Err(CliError::failure(e).with_hint("Check the workflow name, GITEA_TOKEN's scope and the network."))
        }
    }
}

/// A dispatch whose run nobody has seen. `./dev land` knows it by [`dispatch::PERHAPS_SENT`], and says then that nothing is sent again.
fn not_known(why: &str, git_ref: &str) -> CliError {
    eprintln!("{}{git_ref}", dispatch::PERHAPS_SENT);
    CliError::new(Exit::NotMeasured, format!("{why}."))
        .with_hint("Do not dispatch again: look for the run in Gitea's Actions list by `[dispatch <id>]` in its title.")
}

/// Takes a builder trial's turn in the queue ([`dispatch_queue`]): joins it, waits for the turn (printing its place and what it waits
/// behind), and returns the admitted ticket. The wait is bounded by the queue's backstop, not by `--max`.
fn wait_for_turn(
    req: &dispatch::Request,
    branch: &str,
    server: &str,
    repo: &str,
    token: &str,
    health: &mut crate::health::Health<'_>,
) -> Result<dispatch_queue::Ticket, CliError> {
    let hint = "Set PADDOCK_CI_QUEUE_ROOT, or check `./dev places`.";
    let root =
        dispatch_queue::queue_root().ok_or_else(|| CliError::failure("the trial queue folder cannot be derived.").with_hint(hint))?;
    let reservation_root = reservation::lock_root().ok_or_else(|| {
        CliError::failure("the train reservation folder cannot be derived.")
            .with_hint("Set PADDOCK_TRAIN_CI_LOCK_ROOT, or check `./dev places`.")
    })?;
    let me = paddock_proc::ProcessId::of(std::process::id())
        .ok_or_else(|| CliError::failure("this process's start time cannot be read, so it cannot hold a place in the queue."))?;
    let seq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64);
    let queue = dispatch_queue::Queue::new(root);
    let mut ticket = queue.join(branch, seq, me).map_err(|e| CliError::failure(e).with_hint(hint))?;
    let mut log = std::io::stderr();
    let target = dispatch::Target { server, repo, token };
    let limit = dispatch_queue::turn_limit(req.max);
    match dispatch_queue::wait_turn(
        &mut CurlHttp,
        &target,
        &queue,
        &mut ticket,
        &mut reservation::LockSlots::new(reservation_root),
        &mut dispatch::system_clock(),
        limit,
        req.interval,
        &mut log,
        Some(health),
    ) {
        Ok(Ok(waited)) => {
            eprintln!(
                "dispatch: {branch} has its turn after {}; --max {} counts from here",
                crate::wait::fmt_duration(waited),
                crate::wait::fmt_duration(req.max)
            );
            Ok(ticket)
        }
        Ok(Err(dispatch::Dispatched::StillBusy { last } | dispatch::Dispatched::ServiceDown { last })) => {
            Err(CliError::failure(format!("not dispatched: {last}."))
                .with_hint("The queue moves when a trial or a train run finishes: wait for those (`./dev wait --ci-run <id> --max <duration>`), then dispatch again."))
        }
        Ok(Err(dispatch::Dispatched::RunnerOffline { runners })) => Err(CliError::failure(format!("not dispatched: runner offline: {runners}."))
            .with_hint("Bring the runner back online, then dispatch again.")),
        Ok(Err(dispatch::Dispatched::Yes { .. })) => unreachable!("wait_turn never sends"),
        Err(e) => {
            eprintln!("::error::dispatch: {e}");
            Err(CliError::failure(e).with_hint("Check the workflow name, GITEA_TOKEN's scope and the network."))
        }
    }
}

/// The guards of a train dispatch ([`dispatch_guards::check_train`]) with the coordinator's overrides; a blocking refusal ends the command
/// (exit 4, or 6 when the guard could not look).
fn train_guards(
    a: &Args,
    root: &std::path::Path,
    read: dispatch::ReadWorkflow<'_>,
    token: &str,
    req: &dispatch::Request,
) -> Result<Vec<serde_json::Value>, CliError> {
    let target = dispatch::Target {
        server: &a.server,
        repo: &a.repo,
        token,
    };
    let overrides = dispatch_guards::Overrides {
        full_anyway: a.full_anyway.as_deref(),
    };
    dispatch_guards::check_train(&mut CurlHttp, &target, root, read, req, overrides, &mut std::io::stderr()).map_err(|s| {
        CliError::new(if s.not_measured { Exit::NotMeasured } else { Exit::Refused }, s.message)
            .with_hint("The ::error:: line above names the next step.")
    })
}

/// The trial merge of `--trial`: the ref to dispatch and the `base` input. A conflict or a merge-check finding is a failure with
/// its `::error::` line and nothing is pushed.
fn trial_merge(
    a: &Args,
    root: &std::path::Path,
    branch: &str,
    token: &str,
) -> Result<(crate::queue::real::GitTrain, String, String), CliError> {
    use crate::queue::real::GitTrain;
    let scratch = crate::places::trial_dir(
        crate::kept_names::For::Kept(crate::kept_names::Kept::TrialClone),
        root,
        a.trial_dir.as_deref(),
        &|k| std::env::var(k).ok(),
    )?;
    let url = format!("{}/{}.git", a.server.trim_end_matches('/'), a.repo);
    let fail = |why: String| {
        eprintln!("::error::trial: {why}");
        CliError::failure(why).with_hint("Check the branch name, GITEA_TOKEN's write scope and the network.")
    };
    // The trial waits for its clone, and its push holds while Gitea is down, for at most this command's own --max (already validated by
    // parse_request).
    let max = crate::wait::parse_duration(&a.max).map_err(fail)?;
    let mut g = GitTrain::open_at_most(&url, &scratch, Some(token.to_string()), max).map_err(fail)?;
    // The trial runs no code of the branch: generator checks and the member gate need a checkout.
    let check = crate::merge_check::check_synthetic;
    let prepared = trial::prepare_with(
        &g,
        &trial::Trial {
            onto: a.onto.as_deref(),
            relands: &a.reland,
            activate: &a.activate,
            answers: &crate::merge_check::answer_lines,
            ..trial::Trial::new(branch, &check)
        },
    );
    // The merge, the check and the push are done with the clone: the dispatch that follows waits for a runner, and another agent's trial
    // must not wait behind that (ER-43: a waiter never holds what the work it waits for needs).
    g.release_clone();
    match prepared.map_err(fail)? {
        trial::Outcome::Ready {
            trial_ref,
            target,
            target_sha,
            head,
        } => {
            eprintln!(
                "trial: {branch} merged onto {target} ({}) as {}; pushed {trial_ref}",
                &target_sha[..target_sha.len().min(9)],
                &head[..head.len().min(9)]
            );
            Ok((g, trial_ref, target_sha))
        }
        trial::Outcome::Conflict { target, files } => {
            let why = format!(
                "{branch} conflicts with {target} in {} file(s): {}. Next step: send the branch back to its author to merge {target} and resolve them; nothing was dispatched",
                files.len(),
                files.join(", ")
            );
            Err(CliError::new(Exit::Findings, format!("::error::trial: {why}")))
        }
        trial::Outcome::Findings(text) => {
            eprintln!("::error::trial: the merge check found something in {branch} merged onto the train; nothing was dispatched");
            Err(CliError::new(Exit::Findings, text))
        }
    }
}

/// Declares the run's role in the request: `landing` is `--landing`; the request carries it and its dispatch token says so
/// (`<nonce>.<kind>.landing`, [`crate::ci_runs::role`] reads it back). Returns the token, `None` for a workflow that declares no input
/// for it. A `dispatch_id` the caller gave must agree with `landing`.
fn declare_token(req: &mut dispatch::Request, landing: bool, read: dispatch::ReadWorkflow<'_>) -> Result<Option<String>, String> {
    req.landing = landing;
    let (inputs, id) = dispatch::with_dispatch_id(&req.workflow, read, std::mem::take(&mut req.inputs), landing)?;
    req.inputs = inputs;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    /// Refused before anything is read or sent, by any workflow.
    #[test]
    fn a_measurement_branch_is_not_dispatched() {
        for words in [
            &["ci.yml", "--trial", "measure/x"][..],
            &["ci.yml", "--ref", "measure/x"],
            &["run-test.yml", "--ref", "refs/heads/trial/measure/x"],
        ] {
            let cli = Cli::try_parse_from(["x"].iter().chain(words).chain(&["--max", "1h", "--root", "/nowhere"])).unwrap();
            let e = execute(&cli.args).unwrap_err().text();
            assert!(
                e.contains("not dispatched") && e.contains("is a measurement branch"),
                "{words:?}: {e}"
            );
        }
    }

    fn request() -> dispatch::Request {
        dispatch::parse_request("ci.yml", "ci/x", &[], "10m", None, dispatch::LocalLanding::none()).unwrap()
    }

    const TAGGED: &str = "run-name: x\non:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        required: false\n";

    #[test]
    fn the_command_the_last_look_prints_is_accepted_by_the_argument_parser() {
        use crate::ci_runs::verdict::{Verdict, landing_base_refused};
        let Verdict::Red { reason, .. } = landing_base_refused(9000, "abcdef0123456789", "run 8900: red", "ci.yml") else {
            panic!("a red verdict")
        };
        let printed = reason.split('`').nth(1).expect("the command is in backticks");
        let argv: Vec<&str> = printed
            .split_whitespace()
            .skip(3)
            .map(|a| if a == "<branch>" { "ci/x" } else { a })
            .collect();
        let cli = Cli::try_parse_from(std::iter::once("dispatch").chain(argv.iter().copied())).expect(printed);
        assert!(cli.args.landing, "{printed}");
    }

    /// The trial of another one holds the clone: this one gives up after its own `--max`, before it asks the server for anything.
    #[test]
    fn a_trial_waits_for_the_clone_no_longer_than_its_max() {
        let d = tempfile::tempdir().unwrap();
        let clone = d.path().join("trials");
        let _held = crate::queue::real::CloneHold::take(&clone, None).unwrap();
        let folder = clone.to_str().unwrap();
        let argv = [
            "dispatch",
            "ci.yml",
            "--trial",
            "x",
            "--max",
            "1s",
            "--trial-dir",
            folder,
            "--server",
            "http://127.0.0.1:9",
        ];
        let cli = Cli::try_parse_from(argv).unwrap();
        let Err(e) = trial_merge(&cli.args, d.path(), "x", "t") else {
            panic!("the clone is held")
        };
        assert!(e.message.contains("it was not free after 1 s"), "{}", e.message);
    }

    #[test]
    fn landing_is_a_flag_that_conflicts_with_trial_and_puts_landing_in_the_token() {
        let parse = |argv: &[&str]| Cli::try_parse_from(std::iter::once("dispatch").chain(argv.iter().copied()));
        assert!(
            parse(&["ci.yml", "--ref", "ci/x", "--max", "10m", "--landing"])
                .unwrap()
                .args
                .landing
        );
        assert!(!parse(&["ci.yml", "--ref", "ci/x", "--max", "10m"]).unwrap().args.landing);
        assert!(parse(&["ci.yml", "--trial", "ci/x", "--max", "10m", "--landing"]).is_err());
        // With the flag the token ends `.landing` and the request goes first; without it neither.
        let read = |_: &str| Some(TAGGED.to_string());
        let mut landing = request();
        let id = declare_token(&mut landing, true, &read).unwrap().unwrap();
        assert!(id.ends_with(".full.landing"), "{id}");
        assert!(landing.landing && crate::ci_runs::role::of_dispatch(&landing.git_ref, landing.landing).goes_first());
        let mut plain = request();
        let id = declare_token(&mut plain, false, &read).unwrap().unwrap();
        assert!(!id.ends_with(".landing") && !plain.landing, "{id}");
    }
}
