use crate::cmd::roadmap::{FieldArgs, Here};
use crate::cmd::{Flow, Io};
use devkit_roadmap::State;
use paddock_cli::CliError;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Change an entry. `--state` puts it into inbox, next, parked or dropped; the other states have their own commands. An empty text or
/// list takes a field out.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
    /// What it is, on one line.
    #[arg(long)]
    title: Option<String>,
    /// inbox, next, parked or dropped.
    #[arg(long)]
    state: Option<String>,
    #[command(flatten)]
    fields: FieldArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report((|| {
        let state = match &args.state {
            Some(word) => Some(State::parse(word).ok_or_else(|| {
                let words: Vec<&str> = State::ALL.iter().map(|s| s.word()).collect();
                CliError::usage(format!("{word} is no state.")).with_hint(format!("The states are {}.", words.join(", ")))
            })?),
            None => None,
        };
        let fields = args.fields.into_fields(args.title);
        // The board reads the state in the commit: work that was set aside is neither built nor reviewed (FORMAT.md).
        let what = match state {
            Some(state) => format!("edit {} to {}", args.id, state.word()),
            None => format!("edit {}, state kept", args.id),
        };
        Here::open()?.change(&what, |map, settings, now| {
            let mut said = Vec::new();
            if let Some(state) = state {
                said.push(map.put(args.id, state, now)?);
            }
            if state.is_none() || fields != devkit_roadmap::Fields::default() {
                said.push(map.edit(args.id, fields, &settings.limits)?);
            }
            Ok(said)
        })
    })())
}
