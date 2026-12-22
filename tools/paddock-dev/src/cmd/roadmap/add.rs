use crate::cmd::roadmap::{FieldArgs, Here};
use crate::cmd::{Flow, Io};
use devkit_roadmap::{Fields, State, parse_new};
use paddock_cli::CliError;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// Write down something new: into the inbox, or with `--next` as wanted work. Many at once with `--from <file>`: `format = 1` and one
/// `[[entry]]` for each, without number, state and dates.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// What it is, on one line.
    #[arg(required_unless_present = "from")]
    title: Option<String>,
    /// Wanted already: it stands at the end of the work order, not in the inbox.
    #[arg(long)]
    next: bool,
    /// A file with the entries to add, instead of one title.
    #[arg(long, conflicts_with = "title")]
    from: Option<PathBuf>,
    #[command(flatten)]
    fields: FieldArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report((|| {
        let here = Here::open()?;
        let new: Vec<Fields> = match &args.from {
            Some(file) => {
                let text =
                    std::fs::read_to_string(file).map_err(|e| CliError::usage(format!("{} cannot be read: {e}.", file.display())))?;
                parse_new(&file.display().to_string(), &text).map_err(|p| CliError::usage(p.to_string()))?
            }
            None => vec![args.fields.into_fields(args.title)],
        };
        let state = if args.next { State::Next } else { State::Inbox };
        let what = match new.as_slice() {
            [one] => format!("add {}", one.title.clone().unwrap_or_default()),
            many => format!("add {} entries", many.len()),
        };
        here.change(&what, |map, _, now| {
            new.into_iter()
                .map(|fields| {
                    let title = fields.title.clone().unwrap_or_default();
                    map.add(fields, state, now)
                        .map(|id| format!("{id} is in {}: {title}", state.word()))
                })
                .collect()
        })
    })())
}
