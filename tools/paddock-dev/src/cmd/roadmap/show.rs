use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use crate::roadmap as own;
use devkit_roadmap::show;
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 100;

/// Everything about one entry: its fields, the work that serves it and its long text.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let seen = here.read()?;
        if let Some(broken) = &seen.broken {
            eprintln!("::warning::{broken} Shown is the last committed version.");
        }
        let entry = seen.roadmap.get(args.id).ok_or_else(|| {
            CliError::usage(format!("There is no entry {}.", args.id)).with_hint("Look at `./dev roadmap` for its number.")
        })?;
        let long = here.store.long_note(args.id).map_err(own::told)?;
        let mut data = entry.json();
        data["long"] = serde_json::json!(long);
        Ok(Report::new(
            data,
            own::typed(&show(&seen.roadmap, &seen.settings, &here.now, entry, long.as_deref())),
        ))
    }))
}
