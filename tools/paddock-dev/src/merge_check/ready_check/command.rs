// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{
    Arc, AtomicBool, AtomicUsize, CliError, Cx, Duration, Extras, Git, Instant, Item, Look, MAX_LANES, Mutex, Options, Ordering, Path,
    Readiness, RealStarter, Repo, Report, Spawns, StaticGates, Value, Verdict, branch, branches_open, claim_wait, heartbeat, json,
    member_rule54, ops, report, scratch, start_trials, static_rows, sync_member, token_warning,
};

/// The branch names of a list file: the first word of each line; blank lines and `#` comments are skipped.
pub fn parse_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// Runs the check on the repository of `root` (default: the current one) and prints one line per branch.
pub fn command(root: Option<&Path>, opts: &Options) -> Result<Report, CliError> {
    let mut names = opts.branches.to_vec();
    if let Some(file) = opts.list {
        let text = std::fs::read_to_string(file).map_err(|e| {
            CliError::usage(format!("The list {} cannot be read: {e}.", file.display())).with_hint("Give a file with one branch per line.")
        })?;
        names.extend(parse_list(&text));
    }
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(n.clone()));
    if names.is_empty() {
        return Err(CliError::usage("merge ready-check needs at least one branch.")
            .with_hint("Name the queued branches, or pass --list <file> with one per line."));
    }
    let stop = Arc::new(AtomicBool::new(false));
    crate::stop_signals::stop_on_signals(&stop);
    let lane_wait = crate::wait::parse_duration(opts.max)
        .map_err(|e| CliError::usage(format!("--max {:?} is not a duration: {e}.", opts.max)).with_hint("Give one such as 30m or 2h."))?;
    let rows = static_rows::RealIn(opts.priority);
    let starter = RealStarter { max: opts.trial_max };
    let say = |l: &str| eprintln!("{l}");
    // The dev-targets folder through its one resolver: where the lanes' kept build folders are found to be capped. Unknown: only the
    // folders inside the lanes are capped, and the run says so.
    let repo_root = crate::repo_root::repo_root(root)?;
    let dev_targets = match crate::places::dev_targets(&repo_root, &|n| std::env::var(n).ok()) {
        Ok(d) => Some(d),
        Err(e) => {
            say(&format!(
                "::warning::merge ready-check: the dev-targets folder is unknown ({}), so the lanes' build folders outside their checkouts are not capped",
                e.message
            ));
            None
        }
    };
    if let Some(w) = token_warning(std::env::var("GITEA_TOKEN").ok().as_deref()) {
        say(&w);
    }
    run_with(
        root,
        &names,
        opts.base,
        &rows,
        &member_rule54::Real,
        &sync_member::RealReady,
        MAX_LANES,
        &stop,
        &Extras {
            starter: Some(&starter),
            lane_wait,
            poll: Duration::from_secs(5),
            heartbeat: Duration::from_secs(60),
            say: &say,
            cap: scratch::CAP_BYTES,
            dev_targets: dev_targets.as_deref(),
        },
    )
    .map(|(report, _)| report)
    .map(|mut report| {
        // The train's cut-off (user decision 423): the finished branches no train named are offered, the stale ones get a keep-or-drop line.
        // Read once, after the run; a list that cannot be read is said, never skipped silently (ER-33). Branches named on this run are
        // already offered.
        let at = |names: &[String]| {
            let real = branches_open::Real {
                root: &repo_root,
                trials: false,
                records: opts.records,
            };
            branches_open::open_branches(&real, opts.base, crate::worktree::note::now_secs(), false)
                .map(|o| o.into_iter().filter(|b| !names.contains(&b.name)).collect::<Vec<_>>())
        };
        match at(&names) {
            Ok(open) => {
                let lines = branches_open::cutoff_lines(&open);
                if !lines.is_empty() {
                    report.text.push_str("\nOpen branches no train has (`./dev branches open`):\n");
                    report.text.push_str(&lines.join("\n"));
                }
                if let Value::Object(o) = &mut report.data {
                    o.insert(
                        "openBranches".into(),
                        json!(open.iter().map(branches_open::line).collect::<Vec<_>>()),
                    );
                }
            }
            Err(e) => report
                .text
                .push_str(&format!("\n::warning::merge ready-check: the open branches NOT MEASURED: {e}")),
        }
        report
    })
}

/// [`run_with`] with no starter, no wait and no lines: the behaviour before decisions 386 and 387.
// `rows`, `look` and `ready` are the three seams the tests replace (the static rows, the rule 54 reader, the readiness step).
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(super) fn run(
    root: Option<&Path>,
    names: &[String],
    base: &str,
    rows: &(dyn StaticGates + Sync),
    look: &(dyn Look + Sync),
    ready: &(dyn Readiness + Sync),
    lanes: usize,
    stop: &AtomicBool,
) -> Result<(Report, Spawns), CliError> {
    run_with(root, names, base, rows, look, ready, lanes, stop, &Extras::quiet())
}

/// The refs and the base are read once; the branches run in `lanes` threads (each waits for a free lane at most `extras.lane_wait`),
/// say their result line as they end and a heartbeat while they are in their rows; the branches that need their apps-on trial then get
/// it dispatched, one after another (the runner takes one run at a time); the answer is in the order of `names`.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_with(
    root: Option<&Path>,
    names: &[String],
    base: &str,
    rows: &(dyn StaticGates + Sync),
    look: &(dyn Look + Sync),
    ready: &(dyn Readiness + Sync),
    lanes: usize,
    stop: &AtomicBool,
    extras: &Extras<'_>,
) -> Result<(Report, Spawns), CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let step = |why: String, next: &str| CliError::failure(format!("::error::merge ready-check: {why}. Next step: {next}"));
    let repo = Repo::discover(&root).map_err(|e| step(e.to_string(), "run it inside the repository"))?;
    let worktrees = ops::resolve_root(&repo, None, &|n| std::env::var(n).ok())
        .map_err(|e| step(e.message, "set the worktree root (`git config paddock.worktreeRoot <folder>`)"))?;
    let shared = Git::new(&root);
    let base_sha = shared
        .text(&["rev-parse", "--verify", "--quiet", &format!("{base}^{{commit}}")])
        .map(|t| t.trim().to_string())
        .map_err(|e| {
            step(
                e.explain(&format!("the base {base} is not a commit here")),
                "run `git fetch origin`, or name another --base",
            )
        })?;
    // One read of every branch: the names are looked up here, not asked of git one by one (rule 85), through the one resolver of a
    // member's commit (decision 364: origin's pushed head, never a local copy).
    let refs =
        super::super::member_commit::read_refs(&shared).map_err(|e| step(e, "run `git status` to see what is wrong with the clone"))?;
    let spawns_shared = shared.starts();

    let cx = Cx {
        repo: &repo,
        worktrees: &worktrees,
        base_sha: &base_sha,
        rows,
        look,
        root: &root,
        ready,
        stop,
        extras,
        base,
        in_rows: Mutex::new(Vec::new()),
        last_said: Mutex::new(Instant::now()),
        note: format!("branches: {}", names.join(", ")),
    };
    let resolved: Vec<Result<super::super::member_commit::Resolved, super::super::member_commit::Unresolved>> =
        names.iter().map(|n| super::super::member_commit::resolve_in(&refs, n)).collect();
    let work: Vec<(
        usize,
        &String,
        &Result<super::super::member_commit::Resolved, super::super::member_commit::Unresolved>,
    )> = names.iter().zip(&resolved).enumerate().map(|(i, (n, r))| (i, n, r)).collect();
    let slots: Mutex<Vec<Option<(Item, usize)>>> = Mutex::new(vec![None; names.len()]);
    let no_lane: Mutex<Option<String>> = Mutex::new(None);
    let next = AtomicUsize::new(0);
    let finished = AtomicBool::new(false);
    let lane_threads = lanes.clamp(1, MAX_LANES.min(names.len().max(1)));
    let ended = AtomicUsize::new(0);
    std::thread::scope(|s| {
        // The heartbeat: while a branch is in its rows (queued for a slot or running) the run says so, so a queue with no end is seen.
        s.spawn(|| heartbeat(&cx, &finished, names.len(), &next));
        for _ in 0..lane_threads {
            s.spawn(|| {
                // One lane per thread, held for the thread's whole life: the lock is taken before the first branch and kept until the last.
                let lane = match claim_wait(&cx) {
                    Ok(l) => l,
                    Err(why) => {
                        if let Ok(mut first) = no_lane.lock() {
                            first.get_or_insert(why);
                        }
                        if ended.fetch_add(1, Ordering::SeqCst) + 1 == lane_threads {
                            finished.store(true, Ordering::SeqCst);
                        }
                        return;
                    }
                };
                loop {
                    let at = next.fetch_add(1, Ordering::SeqCst);
                    let Some((i, name, resolved)) = work.get(at).copied() else { break };
                    cx.begin(name);
                    let done = branch(&cx, &lane, i, name, resolved);
                    cx.end(name);
                    (extras.say)(&format!("merge ready-check: {}  {}", name, done.0.verdict.line(base)));
                    if let Ok(mut all) = slots.lock() {
                        all[i] = Some(done);
                    }
                }
                // The lane is done and still ours: its build folders are cut to their cap before the lock goes (user decision 368).
                for line in lane.cap_builds(extras.cap, extras.dev_targets) {
                    (extras.say)(&line);
                }
                if ended.fetch_add(1, Ordering::SeqCst) + 1 == lane_threads {
                    finished.store(true, Ordering::SeqCst);
                }
            });
        }
    });
    let done = slots.into_inner().unwrap_or_default();
    let unreached = no_lane
        .into_inner()
        .ok()
        .flatten()
        .unwrap_or_else(|| "the branch was not reached".into());
    let mut spawns = Spawns {
        shared: spawns_shared,
        per_branch: Vec::new(),
    };
    let mut items: Vec<Item> = names
        .iter()
        .zip(done)
        .map(|(name, d)| {
            let (item, starts) = d.unwrap_or_else(|| {
                (
                    Item {
                        branch: name.clone(),
                        sha: None,
                        stale_local: None,
                        verdict: Verdict::NotMeasured { why: unreached.clone() },
                        start_trial: None,
                    },
                    0,
                )
            });
            spawns.per_branch.push(starts);
            item
        })
        .collect();
    start_trials(&cx, &mut items);
    Ok((report(&items, base, &base_sha, stop.load(Ordering::SeqCst), &spawns), spawns))
}
