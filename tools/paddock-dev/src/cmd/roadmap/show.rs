use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use crate::roadmap as own;
use devkit_roadmap::{about_record, show};
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 100;

/// Everything about one entry: its fields, the work that serves it and its long text. With `--adr` everything about one decision record.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    #[arg(required_unless_present = "adr")]
    id: Option<u32>,
    /// A decision record instead (`0118`, or with the name of its folder `family/0118`): its entries, its texts and the branches that
    /// change them and are not on main.
    #[arg(long, value_name = "NUMBER", conflicts_with = "id")]
    adr: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let seen = here.read()?;
        if let Some(broken) = &seen.broken {
            eprintln!("::warning::{broken} Shown is the last committed version.");
        }
        if let Some(adr) = &args.adr {
            let lines = about_record(&seen.roadmap, &seen.settings, &here.sight, adr).map_err(own::refused)?;
            return Ok(Report::new(serde_json::json!({"adr": adr, "lines": lines}), lines.join("\n")));
        }
        let id = args.id.unwrap_or_default();
        let entry = seen
            .roadmap
            .get(id)
            .ok_or_else(|| CliError::usage(format!("There is no entry {id}.")).with_hint("Look at `./dev roadmap` for its number."))?;
        let long = here.store.long_note(id).map_err(own::told)?;
        let mut data = entry.json();
        data["long"] = serde_json::json!(long);
        Ok(Report::new(
            data,
            own::typed(&show(&seen.roadmap, &seen.settings, &here.now, entry, long.as_deref())),
        ))
    }))
}
