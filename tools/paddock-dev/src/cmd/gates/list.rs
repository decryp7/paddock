use crate::cmd::{Flow, Io};
use crate::gates;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Every check with its gating (use --json).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root.
    #[arg(long)]
    root: Option<PathBuf>,
    /// The revision the register is compared with.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = a.root.clone().or_else(|| crate::ci_runs::find_root(&cwd)).unwrap_or(cwd);
    // The first green run of a flipped check is read from the CI verdict records by the reader `ci landing-held` uses (decision 495).
    let mut resolve = |flip: &str| {
        let mut candidates = vec![flip.to_string()];
        match gates::edge::landings_after(&root, flip, &a.base, gates::first_green::MAX_LANDINGS) {
            Ok(l) => candidates.extend(l),
            Err(why) => return gates::first_green::FirstGreen::NotMeasured(format!("the landings of {flip} cannot be listed ({why})")),
        }
        gates::first_green::derive(&candidates, &mut |sha| match crate::ci_runs::landing_verdict(
            crate::ci_runs::SERVER,
            crate::ci_server::REPO,
            "ci.yml",
            sha,
            &root,
        ) {
            crate::ci_runs::verdict::Verdict::Green { run } | crate::ci_runs::verdict::Verdict::GreenWithFixItems { run, .. } => {
                gates::first_green::Seen::Green(run)
            }
            crate::ci_runs::verdict::Verdict::Red { .. } => gates::first_green::Seen::NotGreen,
            crate::ci_runs::verdict::Verdict::NotMeasured(why) => gates::first_green::Seen::NotMeasured(why),
        })
    };
    Flow::Report(gates::command::list(
        a.root.as_deref(),
        &a.base,
        crate::cli::dev_command_paths(),
        crate::probe::coverage(),
        &mut resolve,
    ))
}
