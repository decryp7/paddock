use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use paddock_cli::Report;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 120;

/// Search what is written down already: the entries, open and finished, the decision records and the notes. The best ten hits with their
/// day, place and wording. A hit has at least half of the words; words under four letters do not count.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// What it is about.
    #[arg(required = true, num_args = 1..)]
    words: Vec<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let (found, unread) = here.search(&here.read()?, &args.words.join(" "))?;
        Ok(Report::new(super::hits(&found, &unread), super::with_unread(found.text(), &unread)))
    }))
}
